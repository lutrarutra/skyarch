//! Keeps the agents' usage limits (`limits.rs`) and what their paid requests cost (`spend.rs`),
//! and tells the bus (`bus/usage.rs`).
//!
//! One thread has both. Everything else only sends it word, so neither a request nor the bus ever
//! waits for a reading or a file. Where the limits come from:
//!
//! - a harness's running session, during its turns and after them (`harness/`);
//! - on demand ([`refresh`]), a process of the harness's own asked for them, on a thread of its
//!   own since it takes seconds: at most every [`READ_EVERY`], however often it is asked.
//!
//! The last readings are kept in `$XDG_STATE_HOME/skyarch/limits.json`, with their time, so the
//! shell has something to show before the first reading of the day.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use jiff::tz::TimeZone;
use serde_json::{Value, json};
use skyarch_model::{Meter, Use};
use skyarch_models::agents::{AGENTS, Agent, SKYARCH};

use crate::bus;
use crate::harness;
use crate::limits::{Billing, Quota, Reading};
use crate::spend::{Ledger, Record};

/// The least time between two readings asked for of an agent.
const READ_EVERY: Duration = Duration::from_secs(2 * 60);
/// The same after one that failed or found nobody signed in: the user may just have changed that.
const RETRY_EVERY: Duration = Duration::from_secs(15);
/// The longest the thread sleeps: a suspended computer's clock runs on.
const LONGEST_SLEEP: i64 = 10 * 60;

enum Job {
    /// A running session said something about its limits.
    Limits(&'static str, Reading),
    /// Someone wants an agent's limits fresh.
    Refresh(&'static Agent),
    /// The reading asked for.
    Read(&'static str, Result<Reading, String>),
    Spent(Record),
}

static JOBS: OnceLock<Sender<Job>> = OnceLock::new();

fn send(job: Job) {
    // Not started, or stopped: nothing is kept.
    if let Some(jobs) = JOBS.get() {
        let _ = jobs.send(job);
    }
}

/// Takes in what a session of `agent` said about its limits.
pub fn limits(agent: &'static str, reading: Reading) {
    send(Job::Limits(agent, reading));
}

/// Reads `agent`'s limits again, unless they were read a moment ago. Returns at once.
pub fn refresh(agent: &'static Agent) {
    send(Job::Refresh(agent));
}

/// Records a paid use of `agent`'s at `provider`, for the chat this thread's request is in.
pub fn spent(agent: &str, provider: &str, used: Use, estimated: bool) {
    let record = Record::new(now(), agent, provider, used, estimated, chat());
    send(Job::Spent(record));
}

/// Records what skyarch's own agent uses at `server`.
pub fn of_server(server: &str) -> Meter {
    let server = server.to_owned();
    Meter::new(move |used| spent(SKYARCH, &server, used, false))
}

thread_local! {
    /// The chat of the request this thread carries out. A request has a thread of its own
    /// (main.rs) and asks its model on it.
    static CHAT: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Has this thread's uses count for `chat`.
pub fn in_chat(chat: Option<&str>) {
    CHAT.set(chat.filter(|c| !c.is_empty()).map(str::to_owned));
}

/// The chat this thread's uses count for, to hand on ([`in_chat`]) to a thread it starts.
pub fn chat() -> Option<String> {
    CHAT.with_borrow(Clone::clone)
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// Starts the thread. Without the bus it only records.
pub fn start(connection: Option<zbus::blocking::Connection>) {
    let (jobs, queue) = mpsc::channel();
    if JOBS.set(jobs.clone()).is_err() {
        return;
    }
    let started = thread::Builder::new()
        .name("agent usage".into())
        .spawn(move || Keeper::open(connection, jobs).run(&queue));
    if let Err(e) = started {
        eprintln!("skyarchd: the agents' usage isn't kept: {e}");
    }
}

/// What is known of an agent's limits.
#[derive(Debug, Default)]
struct Account {
    quota: Quota,
    /// A reading is being made.
    reading: bool,
    /// Why the last one failed.
    error: Option<String>,
    /// When all of them were last read, or tried.
    tried: Option<Instant>,
}

impl Account {
    /// Whether to read them now that someone asks.
    fn due(&self) -> bool {
        let every = if self.error.is_some() || self.quota.billing == Billing::SignedOut {
            RETRY_EVERY
        } else {
            READ_EVERY
        };
        !self.reading && self.tried.is_none_or(|t| t.elapsed() >= every)
    }

    fn json(&self, agent: &Agent, now: i64) -> Value {
        let quota = self.quota.at(now);
        json!({
            "agent": agent.id,
            "name": agent.name,
            "billing": quota.billing,
            "plan": quota.plan,
            "read_at": quota.read_at,
            "reading": self.reading,
            "error": self.error,
            "tightest": quota.tightest(),
            "limits": quota.limits,
        })
    }
}

struct Keeper {
    connection: Option<zbus::blocking::Connection>,
    jobs: Sender<Job>,
    accounts: BTreeMap<&'static str, Account>,
    ledger: Ledger,
    /// Where the readings are kept.
    kept: Option<PathBuf>,
}

/// `$XDG_STATE_HOME/skyarch`.
pub fn state_dir() -> Option<PathBuf> {
    let absolute = |var: &str| {
        std::env::var_os(var)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let state = absolute("XDG_STATE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/state")))?;
    Some(state.join("skyarch"))
}

impl Keeper {
    fn open(connection: Option<zbus::blocking::Connection>, jobs: Sender<Job>) -> Keeper {
        let dir = state_dir();
        let ledger = match &dir {
            Some(dir) => Ledger::open(&dir.join("spend.jsonl"), TimeZone::system()),
            None => Err(io::Error::other("neither XDG_STATE_HOME nor HOME is set")),
        };
        let kept = dir.map(|dir| dir.join("limits.json"));
        let mut quotas = kept.as_deref().map(load).unwrap_or_default();
        Keeper {
            connection,
            jobs,
            accounts: AGENTS
                .iter()
                .filter(|agent| agent.is_harness())
                .map(|agent| {
                    let quota = quotas.remove(agent.id).unwrap_or_default();
                    let account = Account {
                        quota,
                        ..Account::default()
                    };
                    (agent.id, account)
                })
                .collect(),
            ledger: ledger.unwrap_or_else(|e| {
                eprintln!("skyarchd: what requests cost isn't kept: {e}");
                Ledger::unsaved(TimeZone::system())
            }),
            kept,
        }
    }

    fn run(mut self, queue: &Receiver<Job>) {
        loop {
            self.tell();
            // Woken when a limit resets or a day begins, since what is shown changes then.
            let now = now();
            let resets = self.accounts.values();
            let wake = resets
                .filter_map(|account| account.quota.next_reset(now))
                .chain([self.ledger.next_day(now), now + LONGEST_SLEEP])
                .min()
                .unwrap_or(now);
            let sleep = Duration::from_secs((wake - now).max(1) as u64);
            let first = match queue.recv_timeout(sleep) {
                Ok(job) => Some(job),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            for job in first.into_iter().chain(queue.try_iter()) {
                self.take(job);
            }
        }
    }

    fn take(&mut self, job: Job) {
        match job {
            Job::Limits(agent, reading) => self.read(agent, reading),
            Job::Refresh(agent) => {
                let Some(account) = self.accounts.get_mut(agent.id) else {
                    return;
                };
                if !account.due() || harness::program(agent).is_err() {
                    return;
                }
                let jobs = self.jobs.clone();
                let spawned = thread::Builder::new()
                    .name(format!("limits {}", agent.id))
                    .spawn(move || {
                        let read = harness::read_limits(agent);
                        let _ = jobs.send(Job::Read(agent.id, read));
                    });
                account.tried = Some(Instant::now());
                account.reading = spawned.is_ok();
            }
            Job::Read(agent, read) => {
                if let Some(account) = self.accounts.get_mut(agent) {
                    account.reading = false;
                    account.error = read.as_ref().err().cloned();
                }
                match read {
                    Ok(reading) => self.read(agent, reading),
                    Err(e) => eprintln!("skyarchd: the usage limits of {agent}: {e}"),
                }
            }
            Job::Spent(record) => {
                if let Err(e) = self.ledger.add(&record) {
                    eprintln!("skyarchd: can't write down what a request cost: {e}");
                }
            }
        }
    }

    fn read(&mut self, agent: &'static str, reading: Reading) {
        let Some(account) = self.accounts.get_mut(agent) else {
            return;
        };
        if reading.full {
            account.tried = Some(Instant::now());
            account.error = None;
        }
        account.quota.take(reading, now());
        if let Some(path) = &self.kept {
            let quotas = self.accounts.iter().map(|(id, a)| (*id, &a.quota));
            if let Err(e) = save(path, &quotas.collect()) {
                eprintln!("skyarchd: can't keep the usage limits: {e}");
            }
        }
    }

    /// Tells the bus how things stand.
    fn tell(&self) {
        let Some(connection) = &self.connection else {
            return;
        };
        let now = now();
        let limits: Vec<Value> = AGENTS
            .iter()
            .filter_map(|agent| Some(self.accounts.get(agent.id)?.json(agent, now)))
            .collect();
        bus::usage::publish(
            connection,
            Value::Array(limits).to_string(),
            self.ledger.json(now).to_string(),
        );
    }
}

fn load(path: &Path) -> BTreeMap<String, Quota> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Writes the readings, for the user only, in one rename.
fn save(path: &Path, quotas: &BTreeMap<&str, &Quota>) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let new = path.with_extension("json.new");
    let _ = fs::remove_file(&new);
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&new)?;
    file.write_all(&serde_json::to_vec_pretty(quotas).map_err(io::Error::other)?)?;
    fs::rename(new, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::{Limit, State};

    fn keeper(kept: Option<PathBuf>) -> Keeper {
        Keeper {
            connection: None,
            jobs: mpsc::channel().0,
            accounts: BTreeMap::from([("codex", Account::default())]),
            ledger: Ledger::unsaved(TimeZone::UTC),
            kept,
        }
    }

    fn reading(full: bool, percent: f64) -> Reading {
        Reading {
            billing: Billing::Subscription,
            plan: Some("ChatGPT Plus".into()),
            limits: vec![Limit {
                id: "codex:300m".into(),
                label: "5 hours".into(),
                used_percent: Some(percent),
                resets_at: Some(now() + 3600),
                state: State::of(Some(percent)),
                ..Limit::default()
            }],
            full,
        }
    }

    #[test]
    fn readings_outlive_the_daemon() {
        let dir = std::env::temp_dir().join(format!("skyarchd-limits-{}", std::process::id()));
        let path = dir.join("limits.json");
        let _ = fs::remove_dir_all(&dir);
        let mut keeper = keeper(Some(path.clone()));
        keeper.take(Job::Limits("codex", reading(true, 85.0)));
        keeper.take(Job::Limits("codex", reading(false, 90.0)));
        let kept = load(&path);
        assert_eq!(kept["codex"], keeper.accounts["codex"].quota);
        let codex = Agent::find("codex").unwrap();
        let json = keeper.accounts["codex"].json(codex, now());
        assert_eq!(json["billing"], "subscription");
        assert_eq!(json["tightest"], "codex:300m");
        assert_eq!(json["limits"][0]["state"], "near");
        assert!(json["limits"][0].get("max").is_none());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_dir_all(&dir).unwrap();
        assert!(load(&path).is_empty());
    }

    #[test]
    fn a_failed_reading_keeps_the_last_one_and_is_tried_again_sooner() {
        let mut keeper = keeper(None);
        assert!(keeper.accounts["codex"].due());
        keeper.take(Job::Read("codex", Ok(reading(true, 10.0))));
        assert!(!keeper.accounts["codex"].due());
        keeper.take(Job::Read("codex", Err("it didn't answer".into())));
        let account = keeper.accounts.get_mut("codex").unwrap();
        assert_eq!(account.quota.limits.len(), 1);
        assert!(account.error.is_some() && !account.due());
        account.tried = Instant::now().checked_sub(RETRY_EVERY);
        assert!(account.due());
        account.error = None;
        assert!(!account.due());
        account.reading = true;
        account.tried = None;
        assert!(!account.due());
    }

    #[test]
    fn an_agent_never_read_says_nothing() {
        let codex = Agent::find("codex").unwrap();
        let json = Account::default().json(codex, now());
        assert_eq!(json["billing"], "unknown");
        assert_eq!(
            (&json["read_at"], &json["tightest"]),
            (&Value::Null, &Value::Null)
        );
        assert_eq!(json["limits"], json!([]));
    }
}
