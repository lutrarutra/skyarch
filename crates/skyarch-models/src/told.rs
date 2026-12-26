//! What services told of their models ([`skyarch_model::list`]): asked when the person adds one, and again now and
//! then ([`refresh`]), and kept in `~/.local/share/skyarch/services.json`. Losing it loses nothing of the person's:
//! what they chose is in the catalog. It says nothing of where anything is sent, and nothing guessed is in it.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use skyarch_model::{About, At, Like, Listing, Offered, Speaks, Unlisted};

use crate::keyring::Keyring;
use crate::{Api, Catalog, Error, LOCAL, OPENROUTER, Paths, Result, Server, services};

/// How old a list may be until it is asked for again.
const FRESH: Duration = Duration::from_secs(6 * 60 * 60);
/// Of this computer's own server, which is asked nothing over a network.
const FRESH_HERE: Duration = Duration::from_secs(60);
/// How long after one that didn't come.
const AGAIN: Duration = Duration::from_secs(10 * 60);
/// What skyarch-llama.service has its models started with.
const LOCAL_WINDOW: u64 = 16_384;

/// All that was told, by service.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Told {
    #[serde(default)]
    services: BTreeMap<String, OfService>,
}

/// What one told.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OfService {
    /// Where it was asked: at another address it may be another.
    url: String,
    /// When its list came, in seconds since 1970; None: it has given none.
    at: Option<u64>,
    pub models: Vec<Offered>,
    /// How it can be asked beside what is known of its kind, by its word or as it did.
    pub speaks: Vec<Speaks>,
    /// How it can't, as it turned out.
    pub silent: Vec<Speaks>,
}

impl OfService {
    pub fn model(&self, id: &str) -> Option<&Offered> {
        self.models.iter().find(|one| one.id == id)
    }

    /// Whether it gave a list and `id` isn't in it.
    fn lacks(&self, id: &str) -> bool {
        self.at.is_some() && self.model(id).is_none()
    }
}

impl Told {
    /// What is kept; nothing where that can't be read.
    pub fn load(paths: &Paths) -> Told {
        let kept = fs::read(&paths.told).ok();
        kept.and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    /// What `server` told, at the address that it has.
    pub fn of(&self, server: &Server) -> Option<&OfService> {
        let kept = self.services.get(&server.id)?;
        (kept.url == server.url).then_some(kept)
    }

    /// What is known of the model `id` of `server`, and what the person said of its window.
    pub(crate) fn about(&self, server: &Server, id: &str, window: Option<u64>) -> About {
        let told = self.of(server).and_then(|told| told.model(id));
        let mut about = told.map(|told| told.about.clone()).unwrap_or_default();
        about.window = window.or(about.window);
        if server.id == LOCAL {
            about.window.get_or_insert(LOCAL_WINDOW);
        }
        about
    }

    pub(crate) fn lacks(&self, server: &Server, id: &str) -> bool {
        server.id != LOCAL && self.of(server).is_some_and(|told| told.lacks(id))
    }

    fn change(paths: &Paths, change: impl FnOnce(&mut Told)) -> Result<()> {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let was = Told::load(paths);
        let mut told = was.clone();
        change(&mut told);
        if told == was {
            return Ok(());
        }
        if let Some(folder) = paths.told.parent() {
            fs::create_dir_all(folder)?;
        }
        let new = paths.told.with_extension("json.new");
        let mut file = fs::OpenOptions::new();
        let file = file.write(true).create(true).truncate(true).mode(0o600);
        file.open(&new)?.write_all(&serde_json::to_vec(&told)?)?;
        Ok(fs::rename(new, &paths.told)?)
    }

    fn entry(&mut self, server: &Server) -> &mut OfService {
        let kept = self.services.entry(server.id.clone()).or_default();
        if kept.url != server.url {
            *kept = OfService {
                url: server.url.clone(),
                ..OfService::default()
            };
        }
        kept
    }

    fn keep(paths: &Paths, server: &Server, listing: &Listing) -> Result<()> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        Told::change(paths, |told| {
            let kept = told.entry(server);
            kept.at = now.ok().map(|now| now.as_secs());
            kept.models = listing.models.clone();
            for how in &listing.speaks {
                if !kept.speaks.contains(how) {
                    kept.speaks.push(*how);
                }
                kept.silent.retain(|other| other != how);
            }
        })
    }

    pub(crate) fn forget(paths: &Paths, server: &str) -> Result<()> {
        Told::change(paths, |told| {
            told.services.remove(server);
        })
    }

    fn age(&self, server: &Server) -> Option<Duration> {
        let at = UNIX_EPOCH + Duration::from_secs(self.of(server)?.at?);
        // One from the future is as good as none.
        SystemTime::now().duration_since(at).ok()
    }
}

/// A request showed whether `server`, one of the person's own, can be asked by `how`.
pub fn learn(paths: &Paths, server: &Server, how: Speaks, can: bool) -> Result<()> {
    Told::change(paths, |told| {
        let kept = told.entry(server);
        let (to, from) = match can {
            true => (&mut kept.speaks, &mut kept.silent),
            false => (&mut kept.silent, &mut kept.speaks),
        };
        from.retain(|other| *other != how);
        if !to.contains(&how) {
            to.push(how);
        }
    })
}

/// Why there is no list, for people.
pub fn why(unlisted: &Unlisted, server: &Server) -> String {
    let (name, url) = (services::name(&server.id), &server.url);
    match unlisted {
        Unlisted::KeyRefused => format!("{name} doesn't accept this key."),
        Unlisted::KeyWanted => format!("{name} wants a key."),
        Unlisted::NoAnswer => format!("Nothing answers at {url}."),
        Unlisted::Certificate => {
            format!("Nobody vouches that {url} is who it says: its certificate isn't valid.")
        }
        Unlisted::Elsewhere(Some(host)) => {
            format!(
                "The service says that it is at {host} now. If that is right, give that address."
            )
        }
        Unlisted::Elsewhere(None) => "The service says that it is somewhere else now.".into(),
        Unlisted::NoList => format!("{name} answers, but has no list of its models."),
        Unlisted::Failed(429) => format!("{name} was asked too often. Try again later."),
        Unlisted::Failed(status) => {
            format!("{name} can't answer now (error {status}). Try again later.")
        }
    }
}

/// Asks `server` for its list.
pub(crate) fn ask(server: &Server, key: Option<&str>) -> std::result::Result<Listing, Unlisted> {
    let known = server.id == LOCAL || crate::builtin_servers().contains(server);
    skyarch_model::list(At {
        like: match server.api {
            Api::Anthropic => Like::Anthropic,
            Api::Gemini => Like::Gemini,
            Api::OpenAi if server.id == OPENROUTER => Like::OpenRouter,
            Api::OpenAi => Like::OpenAi,
        },
        url: &server.url,
        bare: server.bare,
        key,
        unknown: !known,
    })
}

/// The models `server` offers now, which are kept; or why it doesn't say.
pub fn offered(
    paths: &Paths,
    server: &Server,
) -> Result<std::result::Result<Vec<Offered>, Unlisted>> {
    let key = crate::key_for(server)?;
    Ok(match ask(server, key.as_deref()) {
        Ok(listing) => {
            Told::keep(paths, server, &listing)?;
            Ok(listing.models)
        }
        Err(why) => Err(why),
    })
}

/// Asks every service in use again whose list is old, and says whether one had something new. One that doesn't
/// answer is left as it was, and in peace for a while.
pub fn refresh(paths: &Paths) -> Result<bool> {
    static TRIED: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
    let catalog = Catalog::load(paths)?;
    let was = Told::load(paths);
    let used = |server: &Server| {
        server.id == LOCAL
            || catalog.servers.iter().any(|own| own.id == server.id)
            || catalog.hosted.iter().any(|one| one.server == server.id)
    };
    for server in catalog.servers().iter().filter(|server| used(server)) {
        let fresh = if server.id == LOCAL {
            FRESH_HERE
        } else {
            FRESH
        };
        if was.age(server).is_some_and(|age| age < fresh) {
            continue;
        }
        {
            let mut tried = TRIED.lock().unwrap_or_else(PoisonError::into_inner);
            let tried = tried.get_or_insert_default();
            let at = format!("{} {}", paths.told.display(), server.url);
            let wait = fresh.min(AGAIN);
            if tried.get(&at).is_some_and(|then| then.elapsed() < wait) {
                continue;
            }
            tried.insert(at, Instant::now());
        }
        // Nor one that nothing may be sent to.
        let _ = offered(paths, server);
    }
    let mut now = Told::load(paths);
    for (id, kept) in &mut now.services {
        // That it was asked is nothing new.
        kept.at = was.services.get(id).and_then(|was| was.at).or(kept.at);
    }
    Ok(now != was)
}

/// A service as the person typed it, or the new key of one.
#[derive(Debug, Clone, Default)]
pub struct Wanted {
    pub id: String,
    /// The address that one of theirs has in the list; empty for one that isn't there yet.
    pub from: String,
    pub url: String,
    /// Of one that isn't there yet.
    pub api: Option<Api>,
    /// It is taken also without a list.
    pub anyway: bool,
}

/// The addresses that `url` may stand for: people copy it with `/v1` and without, and some services have none.
fn forms(url: &str, api: Api) -> Vec<(String, bool)> {
    let mut url = url.trim().trim_end_matches('/');
    for end in ["/models", "/chat/completions", "/responses", "/messages"] {
        url = url.strip_suffix(end).unwrap_or(url);
    }
    let without = |end: &str| url.strip_suffix(end).unwrap_or(url).to_owned();
    match api {
        Api::Anthropic => vec![(without("/v1"), false)],
        Api::Gemini => vec![(without("/v1beta"), false)],
        Api::OpenAi => vec![(without("/v1"), false), (without("/v1"), true)],
    }
}

/// The first of `servers`, all the same one at addresses that may be meant, that gives its list.
fn first_that_answers(
    servers: Vec<Server>,
    key: Option<&str>,
) -> std::result::Result<(Server, Listing), Unlisted> {
    let mut why = Unlisted::NoList;
    for server in servers {
        match ask(&server, key) {
            Ok(listing) => return Ok((server, listing)),
            // The other is on the same computer.
            Err(none @ (Unlisted::NoAnswer | Unlisted::Certificate)) => return Err(none),
            // That a key is wrong says more than that there is no list.
            Err(other) if why == Unlisted::NoList => why = other,
            Err(_) => {}
        }
    }
    Err(why)
}

/// Adds the service `wanted`, or gives one that is there another key or address: only once it has given its list,
/// which also tries the key. Until then nothing is kept of it. Without `key` one that it has stays, for the same
/// address alone.
pub fn set_up(
    paths: &Paths,
    wanted: &Wanted,
    key: Option<&str>,
) -> Result<std::result::Result<Vec<Offered>, Unlisted>> {
    let key = key.map(str::trim).filter(|key| !key.is_empty());
    let there = Catalog::load(paths)?.server(&wanted.id);
    let known = there
        .as_ref()
        .is_some_and(|server| crate::builtin_servers().contains(server));
    let wrong = |why: &str| Error::Invalid(format!("{} {why}", wanted.id));
    let servers: Vec<Server> = match &there {
        Some(server) if known => match server.key && server.url == wanted.url {
            true => vec![server.clone()],
            false => return Err(wrong("is one that skyarch knows")),
        },
        Some(server) if wanted.from == server.url => {
            let same = wanted.url == server.url;
            let forms = match same {
                true => vec![(server.url.clone(), server.bare)],
                false => forms(&wanted.url, server.api),
            };
            let at = |(url, bare)| Server {
                url,
                bare,
                key: server.key || key.is_some(),
                ..server.clone()
            };
            forms.into_iter().map(at).collect()
        }
        Some(_) if wanted.from.is_empty() => return Err(wrong("is the name of another service")),
        Some(_) => return Err(wrong("has another address now: look again")),
        None if !wanted.from.is_empty() => return Err(wrong("isn't in the list any more")),
        None => {
            let api = wanted.api.unwrap_or(Api::OpenAi);
            let at = |(url, bare)| Server {
                id: wanted.id.clone(),
                api,
                url,
                bare,
                key: key.is_some(),
            };
            forms(&wanted.url, api).into_iter().map(at).collect()
        }
    };
    // Whether it can be added, before anything is sent there.
    if !known {
        for server in &servers {
            Catalog::load(paths)?.add_server(server.clone())?;
        }
    }
    let Some(first) = servers.first().cloned() else {
        return Ok(Err(Unlisted::NoList));
    };
    let kept = match key {
        None if first.key => match Keyring::open()?.standing(&first)? {
            Ok(()) => crate::key_for(&first)?,
            Err(_) => return Ok(Err(Unlisted::KeyWanted)),
        },
        _ => None,
    };
    if key.is_some() || (!first.key && first.is_remote()) {
        // Before it is sent, so that nobody pastes one for nothing.
        Keyring::open()?;
    }
    let (server, listing) = match first_that_answers(servers, key.or(kept.as_deref())) {
        Ok(found) => found,
        Err(Unlisted::NoList) if wanted.anyway => (first, Listing::default()),
        Err(why) => return Ok(Err(why)),
    };
    if let Some(key) = key {
        Keyring::open()?.set_for(&server, key)?;
    } else if !server.key && server.is_remote() {
        // The person gave this address; a key says so of its own.
        Keyring::open()?.confirm(&server)?;
    }
    if !known {
        Catalog::change(paths, |catalog| {
            // As it was when it was asked.
            let still = catalog.server(&wanted.id);
            if still != there {
                return Err(wrong("was changed meanwhile: look again"));
            }
            catalog.add_server(server.clone())
        })?;
    }
    if !listing.models.is_empty() {
        Told::keep(paths, &server, &listing)?;
    }
    Ok(Ok(listing.models))
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::net::TcpListener;
    use std::thread;

    use super::*;
    use crate::Hosted;

    /// A service on this computer with a list at `path`, whose answers `body` may change.
    fn service(path: &'static str, body: &'static Mutex<&'static str>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for client in listener.incoming() {
                let mut client = client.unwrap();
                let mut got = Vec::new();
                let mut part = [0; 4096];
                while !got.ends_with(b"\r\n\r\n") {
                    match client.read(&mut part) {
                        Ok(n @ 1..) => got.extend_from_slice(&part[..n]),
                        _ => break,
                    }
                }
                let has = String::from_utf8_lossy(&got).starts_with(&format!("GET {path} "));
                let (status, body) = match has {
                    true => (200, *body.lock().unwrap()),
                    false => (404, "{}"),
                };
                let answer = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = client.write_all(answer.as_bytes());
            }
        });
        url
    }

    fn wanted(id: &str, url: &str) -> Wanted {
        Wanted {
            id: id.into(),
            url: url.into(),
            api: Some(Api::OpenAi),
            ..Wanted::default()
        }
    }

    const TWO: &str = r#"{"data": [{"id": "a", "max_model_len": 8192}, {"id": "b"}]}"#;

    #[test]
    fn a_service_is_added_with_its_list_or_not_at_all() {
        static LIST: Mutex<&str> = Mutex::new(TWO);
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::under(folder.path());
        let url = service("/v1/models", &LIST);
        // As people copy it.
        for (id, typed) in [
            ("one", url.clone()),
            ("two", format!("{url}/v1/")),
            ("three", format!("{url}/v1/models")),
        ] {
            let models = set_up(&paths, &wanted(id, &typed), None).unwrap().unwrap();
            assert_eq!(models.len(), 2);
            let server = Catalog::load(&paths).unwrap().server(id).unwrap();
            assert_eq!(
                (server.url, server.bare, server.key),
                (url.clone(), false, false)
            );
        }
        assert!(set_up(&paths, &wanted("one", &url), None).is_err());
        assert!(set_up(&paths, &wanted("openai", &url), None).is_err());

        let bare = service("/v4/models", &LIST);
        set_up(&paths, &wanted("bare", &format!("{bare}/v4")), None)
            .unwrap()
            .unwrap();
        let server = Catalog::load(&paths).unwrap().server("bare").unwrap();
        assert_eq!((server.url, server.bare), (format!("{bare}/v4"), true));

        let was = fs::read(&paths.catalog).unwrap();
        let none = wanted("none", &format!("{url}/elsewhere"));
        assert_eq!(set_up(&paths, &none, None).unwrap(), Err(Unlisted::NoList));
        let nobody = wanted("nobody", "http://127.0.0.1:1");
        let nobody = set_up(&paths, &nobody, None).unwrap();
        assert_eq!(nobody, Err(Unlisted::NoAnswer));
        assert_eq!(fs::read(&paths.catalog).unwrap(), was);
        // The last way: the person types the models' names.
        let anyway = Wanted {
            anyway: true,
            ..none
        };
        assert_eq!(set_up(&paths, &anyway, None).unwrap(), Ok(Vec::new()));
        assert!(Catalog::load(&paths).unwrap().server("none").is_some());
    }

    #[test]
    fn another_address_is_taken_once_it_answers() {
        static LIST: Mutex<&str> = Mutex::new(TWO);
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::under(folder.path());
        let (one, other) = (service("/v1/models", &LIST), service("/v1/models", &LIST));
        set_up(&paths, &wanted("lab", &one), None).unwrap().unwrap();
        let to = |from: &str, url: &str| Wanted {
            from: from.into(),
            ..wanted("lab", url)
        };
        let is = || Catalog::load(&paths).unwrap().server("lab").unwrap().url;
        let nobody = set_up(&paths, &to(&one, "http://127.0.0.1:1"), None).unwrap();
        assert_eq!((nobody, is()), (Err(Unlisted::NoAnswer), one.clone()));
        set_up(&paths, &to(&one, &other), None).unwrap().unwrap();
        assert_eq!(is(), other);
        // What was shown isn't so any more.
        assert!(set_up(&paths, &to(&one, &other), None).is_err());
    }

    #[test]
    fn what_was_told_is_kept_and_what_is_gone_is_marked() {
        static LIST: Mutex<&str> = Mutex::new(TWO);
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::under(folder.path());
        let url = service("/v1/models", &LIST);
        set_up(&paths, &wanted("lab", &url), None).unwrap().unwrap();
        for (model, window) in [("a", None), ("b", Some(4096))] {
            let (server, model) = ("lab".into(), model.into());
            let hosted = Hosted {
                server,
                model,
                window,
            };
            Catalog::change(&paths, |catalog| catalog.add_hosted(hosted)).unwrap();
        }
        let listed = || {
            let entries = crate::list(&paths, &Catalog::load(&paths).unwrap()).unwrap();
            let read = |e: crate::Entry| (e.model, e.about.window, e.gone);
            entries.into_iter().map(read).collect::<Vec<_>>()
        };
        let (a, b) = ("a".to_owned(), "b".to_owned());
        let both = [
            (a.clone(), Some(8192), false),
            (b.clone(), Some(4096), false),
        ];
        assert_eq!(listed(), both);
        // Not old yet.
        *LIST.lock().unwrap() = r#"{"data": [{"id": "b"}]}"#;
        assert!(!refresh(&paths).unwrap());
        assert_eq!(listed(), both);
        Told::change(&paths, |told| {
            told.services.get_mut("lab").unwrap().at = Some(1)
        })
        .unwrap();
        assert!(refresh(&paths).unwrap());
        assert_eq!(listed(), [(a, None, true), (b, Some(4096), false)]);
        // Of another address nothing was told.
        let mut server = Catalog::load(&paths).unwrap().server("lab").unwrap();
        assert!(Told::load(&paths).of(&server).is_some());
        server.url = "http://127.0.0.1:1".into();
        assert!(Told::load(&paths).of(&server).is_none());
        fs::write(&paths.told, "{").unwrap();
        assert_eq!(Told::load(&paths), Told::default());
    }

    #[test]
    fn how_it_can_be_asked_is_learned_from_a_request() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::under(folder.path());
        let server = Server {
            id: "lab".into(),
            api: Api::OpenAi,
            url: "http://127.0.0.1:1".into(),
            bare: false,
            key: false,
        };
        let of = || {
            let told = Told::load(&paths);
            let kept = told.of(&server).cloned().unwrap();
            (kept.speaks, kept.silent)
        };
        learn(&paths, &server, Speaks::Responses, false).unwrap();
        assert_eq!(of(), (vec![], vec![Speaks::Responses]));
        learn(&paths, &server, Speaks::Responses, true).unwrap();
        assert_eq!(of(), (vec![Speaks::Responses], vec![]));
        // It never gave a list, so nothing is missing from it.
        assert!(!Told::load(&paths).lacks(&server, "x"));
    }
}
