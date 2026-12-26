//! The daemon's side of the gateway ([`skyarch_gateway`]), through which the other agents ask the person's
//! own models.
//!
//! It is started when an agent is first given such a model and stays for the next. An agent's process gets a
//! [`Ticket`]: the address, a token of its own, and nothing of the person's key. The token ends with the
//! ticket, when the person takes the service away or changes its key ([`look_again`]), and with the daemon.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use skyarch_gateway::{Grant, KeyIn, Order, Told};
use skyarch_models::agents::Agent;
use skyarch_models::shared::{self, Speaks};
use skyarch_models::{About, Api, Catalog, Paths, Server, services, told};

use crate::start;

/// How many requests to a model one of the person's may take until they are asked.
pub const REQUESTS: u32 = 200;
/// How long the gateway may take to say where it listens, and that it knows a new ticket.
const STARTS_WITHIN: Duration = Duration::from_secs(5);
/// The variable an agent finds its token in, where its maker lets one be named.
pub const TOKEN: &str = "SKYARCH_MODEL_TOKEN";

/// What an agent needs to ask one of the person's models.
#[derive(Clone, PartialEq, Eq)]
pub struct Way {
    /// The gateway's port on 127.0.0.1.
    pub port: u16,
    pub token: String,
    pub speaks: Speaks,
    pub server: Server,
    /// The model as its service names it.
    pub model: String,
    /// What is known of it.
    pub about: About,
}

impl std::fmt::Debug for Way {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Way")
            .field("speaks", &self.speaks)
            .field("server", &self.server.id)
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

impl Way {
    #[cfg(test)]
    pub fn for_test(server: &str, model: &str, speaks: Speaks) -> Way {
        let known = skyarch_models::builtin_servers();
        Way {
            port: 7,
            token: "a-token".into(),
            speaks,
            server: known.into_iter().find(|s| s.id == server).unwrap(),
            model: model.into(),
            about: About::default(),
        }
    }

    /// Where it asks, without the protocol's own path.
    pub fn address(&self) -> String {
        address(self.port)
    }

    /// The service, for people.
    pub fn service(&self) -> &str {
        services::name(&self.server.id)
    }
}

/// The gateway's address at `port`.
pub fn address(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// What the gateway tells of a ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    /// The agent used up its requests, and waits.
    UsedUp,
    /// The service refused the person's key.
    KeyRefused,
    /// The service can't be asked the way that the agent asks.
    NotSpoken,
    /// The person took the service or the model away, or changed the key.
    Taken,
}

/// The right of one process to ask one model, until it is dropped.
#[derive(Debug)]
pub struct Ticket {
    way: Way,
    id: u32,
    news: Receiver<News>,
}

/// One that is held, for [`look_again`].
#[derive(Debug)]
struct Live {
    news: Sender<News>,
    /// `server/model`.
    name: String,
    /// What the address and the key were, as a hash.
    was: u64,
    server: Server,
    speaks: Speaks,
}

/// The gateway's process, while it runs. It ends with its standard input, however the daemon ends.
#[derive(Debug)]
struct Running {
    child: Child,
    input: ChildStdin,
    port: u16,
    live: Arc<Mutex<HashMap<u32, Live>>>,
    /// The tickets it knows, as it says so.
    allowed: Receiver<u32>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn running() -> MutexGuard<'static, Option<Running>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

fn held(live: &Mutex<HashMap<u32, Live>>) -> MutexGuard<'_, HashMap<u32, Live>> {
    live.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The program: skyarchd itself, also when its file was replaced meanwhile.
#[cfg(not(test))]
fn program() -> Command {
    let mut command = Command::new("/proc/self/exe");
    command.arg(skyarch_gateway::ARGUMENT);
    command
}

/// In a test, the test that is one (`tests::the_gateway_itself`).
#[cfg(test)]
fn program() -> Command {
    let mut command = Command::new("/proc/self/exe");
    command
        .args(["--exact", "gateway::tests::the_gateway_itself"])
        .args(["--nocapture", "--ignored"]);
    command
}

impl Running {
    fn start() -> Result<Running, String> {
        let failed = |e: io::Error| format!("skyarch's way to your models didn't start: {e}");
        let mut command = program();
        command
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = start::spawn(&mut command).map_err(failed)?;
        let input = child.stdin.take().expect("piped");
        let output = child.stdout.take().expect("piped");
        let live: Arc<Mutex<HashMap<u32, Live>>> = Arc::default();
        let (port, listens) = mpsc::channel();
        let (known, allowed) = mpsc::channel();
        let told = live.clone();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                let (id, news) = match serde_json::from_str::<Told>(&line) {
                    Ok(Told::Port(at)) => {
                        let _ = port.send(at);
                        continue;
                    }
                    Ok(Told::Allowed { id }) => {
                        let _ = known.send(id);
                        continue;
                    }
                    Ok(Told::UsedUp { id }) => (id, News::UsedUp),
                    Ok(Told::KeyRefused { id }) => (id, News::KeyRefused),
                    Ok(Told::NotSpoken { id }) => (id, News::NotSpoken),
                    Ok(Told::Spoken { id }) => {
                        learn(&told, id, true);
                        continue;
                    }
                    Err(_) => continue,
                };
                if news == News::NotSpoken {
                    learn(&told, id, false);
                }
                if let Some(one) = held(&told).get(&id) {
                    let _ = one.news.send(news);
                }
            }
        });
        match listens.recv_timeout(STARTS_WITHIN) {
            Ok(port) => Ok(Running {
                child,
                input,
                port,
                live,
                allowed,
            }),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                Err("skyarch's way to your models didn't start".into())
            }
        }
    }

    /// Whether it still runs.
    fn runs(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Waits until it knows the ticket `id`: a request that came before that would be refused.
    fn knows(&self, id: u32) -> bool {
        let until = Instant::now() + STARTS_WITHIN;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.allowed.recv_timeout(left) {
                Ok(known) if known == id => return true,
                // One that was waited for in vain.
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    }

    fn order(&mut self, order: &Order) -> io::Result<()> {
        let mut line = serde_json::to_string(order).map_err(io::Error::other)?;
        line.push('\n');
        self.input.write_all(line.as_bytes())?;
        self.input.flush()
    }
}

/// Keeps whether the service that the ticket `id` is for can be asked its way, where nobody knew.
fn learn(live: &Mutex<HashMap<u32, Live>>, id: u32, can: bool) {
    let of = held(live)
        .get(&id)
        .map(|one| (one.server.clone(), one.speaks));
    let Some((server, how)) = of else { return };
    let Ok(paths) = Paths::user() else { return };
    // One of the person's own, as it still is in their list.
    let own = Catalog::load(&paths).is_ok_and(|catalog| catalog.servers.contains(&server));
    let kept = told::Told::load(&paths);
    // What one does counts more than what it says of itself.
    if own && (!can || shared::is_unsure(&server, kept.of(&server), how)) {
        let _ = told::learn(&paths, &server, how, can);
    }
}

/// Where it listens, if it runs.
pub fn port() -> Option<u16> {
    running().as_ref().map(|running| running.port)
}

/// The model `name` (`openai/gpt-6-luna`) as it is in the person's list, and its key.
fn find(agent: &Agent, name: &str) -> Result<(Found, Option<String>), String> {
    let paths = Paths::user().map_err(|e| e.to_string())?;
    crate::startup::models_agreed(&paths.catalog)?;
    let offers = shared::offers(&paths, agent).map_err(|e| e.to_string())?;
    let offer = offers
        .into_iter()
        .find(|offer| offer.entry.name == name)
        .ok_or_else(|| format!("{name} isn't in your list any more: choose another model"))?;
    let speaks = offer
        .fits
        .map_err(|why| format!("{} can't use {name}: {why}", agent.name))?;
    let service = services::name(&offer.server.id).to_owned();
    let key = skyarch_models::key_for(&offer.server).map_err(|e| match e {
        skyarch_models::Error::Invalid(_) => {
            format!("{service} has no key: add it in Settings, API models")
        }
        skyarch_models::Error::NotSent(why) => why,
        other => format!("the key for {service} can't be read: {other}"),
    })?;
    let found = Found {
        server: offer.server,
        model: offer.entry.model,
        about: offer.entry.about,
        speaks,
    };
    Ok((found, key))
}

/// One of the person's models, and how an agent asks it.
struct Found {
    server: Server,
    model: String,
    about: About,
    speaks: Speaks,
}

/// What an address and a key are, without keeping the key.
fn hash(server: &Server, key: Option<&str>) -> u64 {
    static STATE: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    STATE.hash_one((&server.url, server.bare, key))
}

/// A token nobody can guess.
fn token() -> Result<String, String> {
    let mut random = [0; 32];
    io::Read::read_exact(
        &mut std::fs::File::open("/dev/urandom").map_err(|e| e.to_string())?,
        &mut random,
    )
    .map_err(|e| e.to_string())?;
    let hex: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("skyarch-{hex}"))
}

impl Ticket {
    /// One for `agent` to ask the model `name` (`openai/gpt-6-luna`). It is of use once it is bound.
    pub fn open(agent: &Agent, name: &str) -> Result<Ticket, String> {
        let (found, key) = find(agent, name)?;
        Ticket::to(found, key, name)
    }

    fn to(found: Found, key: Option<String>, name: &str) -> Result<Ticket, String> {
        let Found {
            server,
            model,
            about,
            speaks,
        } = found;
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let token = token()?;
        let was = hash(&server, key.as_deref());
        let grant = Grant {
            token: token.clone(),
            key,
            key_in: match server.api {
                Api::Anthropic => KeyIn::XApiKey,
                Api::Gemini => KeyIn::XGoogApiKey,
                Api::OpenAi => KeyIn::Bearer,
            },
            url: server.url.clone(),
            bare: server.bare,
            speaks: match speaks {
                Speaks::Messages => skyarch_gateway::Speaks::Messages,
                Speaks::Responses => skyarch_gateway::Speaks::Responses,
                Speaks::Chat => skyarch_gateway::Speaks::Chat,
                Speaks::Gemini => skyarch_gateway::Speaks::Gemini,
            },
            model: model.clone(),
            requests: REQUESTS,
        };
        let mut kept = running();
        if !kept.as_mut().is_some_and(Running::runs) {
            // The tickets of one that broke are of no use any more ([`Ticket::is_current`]).
            *kept = None;
            *kept = Some(Running::start()?);
        }
        let gateway = kept.as_mut().expect("started above");
        gateway
            .order(&Order::Allow { id, grant })
            .map_err(|e| format!("skyarch's way to your models broke: {e}"))?;
        if !gateway.knows(id) {
            // Others may be at work through it: only this one is taken back.
            let _ = gateway.order(&Order::End { id });
            return Err("skyarch's way to your models doesn't answer".into());
        }
        let (news, told) = mpsc::channel();
        let name = name.to_owned();
        held(&gateway.live).insert(
            id,
            Live {
                news,
                name,
                was,
                server: server.clone(),
                speaks,
            },
        );
        Ok(Ticket {
            way: Way {
                port: gateway.port,
                token,
                speaks,
                server,
                model,
                about,
            },
            id,
            news: told,
        })
    }

    /// One for a stand-in, whatever the person's list has.
    #[cfg(test)]
    pub fn for_test(server: &Server, model: &str, speaks: Speaks, key: &str) -> Ticket {
        let name = format!("{}/{model}", server.id);
        let found = Found {
            server: server.clone(),
            model: model.into(),
            about: About::default(),
            speaks,
        };
        Ticket::to(found, Some(key.into()), &name).unwrap()
    }

    pub fn way(&self) -> &Way {
        &self.way
    }

    /// Gives this to the gateway, if that is still the one it is of.
    fn order(&self, order: &Order) {
        if let Some(gateway) = running().as_mut()
            && held(&gateway.live).contains_key(&self.id)
        {
            // One that broke shows at the agent's next request.
            let _ = gateway.order(order);
        }
    }

    /// It is for the process `pid`, and those that starts.
    pub fn bind(&self, pid: u32) {
        self.order(&Order::Bind { id: self.id, pid });
    }

    /// It may take so many requests from now on.
    pub fn refill(&self) {
        self.order(&Order::More {
            id: self.id,
            requests: REQUESTS,
        });
    }

    /// The person's request has ended: until the next one asks for more, what its process asks waits.
    pub fn rest(&self) {
        self.order(&Order::More {
            id: self.id,
            requests: 0,
        });
    }

    /// The person wants no more requests: the one that waits is refused.
    pub fn no_more(&self) {
        self.order(&Order::NoMore { id: self.id });
    }

    /// What came up since it was last asked.
    pub fn news(&self) -> Option<News> {
        self.news.try_recv().ok()
    }

    /// Whether it can go on being used in the next request: the gateway runs, and the person changed nothing.
    pub fn is_current(&self, agent: &Agent) -> bool {
        let ended = std::iter::from_fn(|| self.news()).any(|news| news != News::UsedUp);
        if ended {
            return false;
        }
        let was = {
            let mut kept = running();
            let Some(gateway) = kept.as_mut() else {
                return false;
            };
            if !gateway.runs() {
                return false;
            }
            held(&gateway.live)
                .get(&self.id)
                .map(|one| (one.name.clone(), one.was))
        };
        was.is_some_and(|(name, was)| {
            find(agent, &name).is_ok_and(|(found, key)| hash(&found.server, key.as_deref()) == was)
        })
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.order(&Order::End { id: self.id });
        if let Some(gateway) = running().as_ref() {
            held(&gateway.live).remove(&self.id);
        }
    }
}

/// The person changed a service, its models or its key: a token for what isn't as it was is refused from now on. An
/// answer that is on its way still comes; an agent at work is told to stop ([`News::Taken`]), which ends that too.
pub fn look_again() {
    let live: Vec<(u32, String, u64)> = match running().as_ref() {
        Some(gateway) => held(&gateway.live)
            .iter()
            .map(|(id, one)| (*id, one.name.clone(), one.was))
            .collect(),
        None => return,
    };
    for (id, name, was) in live {
        // Not with anything held: the keyring may ask to be unlocked.
        let choice = Paths::user().and_then(|paths| skyarch_models::named(&paths, &name));
        let same = choice.ok().flatten().is_some_and(|choice| {
            skyarch_models::key_for(&choice.server)
                .is_ok_and(|key| hash(&choice.server, key.as_deref()) == was)
        });
        if same {
            continue;
        }
        if let Some(gateway) = running().as_mut() {
            let _ = gateway.order(&Order::End { id });
            if let Some(one) = held(&gateway.live).get(&id) {
                let _ = one.news.send(News::Taken);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};

    use super::*;

    /// Not a test: what [`program`] starts in one.
    #[test]
    #[ignore = "the gateway of another test"]
    fn the_gateway_itself() {
        skyarch_gateway::program().unwrap();
    }

    /// A service on this computer that answers each request with `status`, and gives what it was sent.
    fn service(status: &'static str) -> (Server, Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (said, asked) = mpsc::channel();
        thread::spawn(move || {
            for client in listener.incoming() {
                let mut client = client.unwrap();
                let mut got = Vec::new();
                let mut part = [0; 4096];
                while !got.ends_with(b"}") {
                    match client.read(&mut part).unwrap() {
                        0 => break,
                        n => got.extend_from_slice(&part[..n]),
                    }
                }
                let _ = said.send(String::from_utf8(got).unwrap());
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\
                     Connection: close\r\n\r\n{{}}"
                );
                client.write_all(answer.as_bytes()).unwrap();
            }
        });
        let server = Server {
            id: "mine".into(),
            api: Api::OpenAi,
            url,
            bare: false,
            key: true,
        };
        (server, asked)
    }

    fn ticket(server: &Server) -> Ticket {
        let key = Some("made-up-key".to_owned());
        let found = Found {
            server: server.clone(),
            model: "m".into(),
            about: About::default(),
            speaks: Speaks::Chat,
        };
        Ticket::to(found, key, "mine/m").unwrap()
    }

    /// The status of a request over `way`.
    fn ask(way: &Way) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", way.port)).unwrap();
        let body = r#"{"model":"m"}"#;
        let head = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\n\
             Content-Length: {}\r\n\r\n{body}",
            way.port,
            way.token,
            body.len()
        );
        stream.write_all(head.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer.split(' ').nth(1).unwrap_or_default().to_owned()
    }

    fn told(ticket: &Ticket) -> Option<News> {
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            if let Some(news) = ticket.news() {
                return Some(news);
            }
            thread::sleep(Duration::from_millis(10));
        }
        None
    }

    #[test]
    fn a_ticket_leads_to_the_service_with_the_key_until_it_is_dropped() {
        let (server, asked) = service("200 OK");
        let one = ticket(&server);
        one.bind(std::process::id());
        assert_eq!(ask(one.way()), "200");
        let got = asked.recv().unwrap().to_lowercase();
        assert!(got.contains("bearer made-up-key"), "{got}");
        assert!(!got.contains(&one.way().token));
        assert!(!format!("{one:?}").contains(&one.way().token));
        // Another's token is another's, and one that is over is nobody's.
        let two = ticket(&server);
        assert_ne!(one.way().token, two.way().token);
        assert_eq!(one.way().port, two.way().port);
        two.bind(std::process::id());
        let over = one.way().clone();
        drop(one);
        assert_eq!(ask(two.way()), "200");
        assert_eq!(ask(&over), "401");
    }

    #[test]
    fn no_core_dump_of_the_daemon_has_a_key() {
        let unit = include_str!("../../../config/systemd/skyarchd.service");
        assert!(unit.contains("\nLimitCORE=0\n"));
    }

    #[test]
    fn nothing_is_asked_between_two_of_the_persons_requests() {
        let (server, asked) = service("200 OK");
        let one = ticket(&server);
        one.bind(std::process::id());
        assert_eq!(ask(one.way()), "200");
        one.rest();
        let way = one.way().clone();
        let later = thread::spawn(move || ask(&way));
        assert_eq!(told(&one), Some(News::UsedUp));
        assert_eq!(asked.try_iter().count(), 1);
        one.refill();
        assert_eq!(later.join().unwrap(), "200");
        assert_eq!(asked.try_iter().count(), 1);
    }

    #[test]
    fn a_refused_key_is_told_and_asked_no_more() {
        let (server, asked) = service("401 Unauthorized");
        let one = ticket(&server);
        one.bind(std::process::id());
        assert_eq!(ask(one.way()), "401");
        assert_eq!(told(&one), Some(News::KeyRefused));
        assert_eq!(ask(one.way()), "401");
        assert_eq!(asked.try_iter().count(), 1);
    }
}
