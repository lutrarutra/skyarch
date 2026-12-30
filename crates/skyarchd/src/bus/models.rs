//! `ai.skyarch.Models1` at `/ai/skyarch/Models1`: getting models, as `skyarch models` does, for
//! the shell's Models window (and, later, for the agent asked in words).
//!
//! Methods (the slow ones run off the bus's thread):
//!
//! - `Search(query)` → `a(sttb)`: Hugging Face GGUF repos, most downloaded first: id,
//!   downloads, likes, whether the model sees images.
//! - `Files(repo)` → `(a(stu), a(st))`: the repo's quantisations (name, bytes, parts) and
//!   vision projectors (file, bytes).
//! - `Pull(repo, quant)` → job: downloads it into the models folder. `Progress(job, file, done,
//!   total)` tells how it goes, a few times a second at most; `Done(job, ok, message)` ends it,
//!   with the model's name or what went wrong. `Cancel(job)` stops it; pulling again resumes.
//! - `Import(path, name)` → name: a GGUF file or folder brought in as a local model (`name`
//!   empty: the file's).
//! - `Remove(name)`: deletes a local model's files, or takes a hosted model out of the list.
//! - `Servers()` → `a(sssbb)`: id, API (`openai`, `anthropic`), URL, whether it takes a key,
//!   whether one is kept.
//! - `Services()` → JSON: the same with all that the settings show of them ([`skyarch_models::services`]).
//! - `Forget(server)`: its key, its models, and itself if it was added by hand.
//! - `Rest(id)`: the model on this computer is let go of until it is next asked.
//! - `SetUp(server, from, url, api, key, anyway)` → JSON: adds a service (`from` empty), or gives one another address (it
//!   has `from`) or key, once it has given its list of models, which also tries the key; nothing is kept before. The JSON
//!   is `{"models": [{"id", "title", "about"}]}`, or `{"wrong", "why"}`: `key`, `address`, `no_list` (with `anyway` it is
//!   added all the same) or `failed`, and it in words. An empty key: the one that is kept, or none.
//! - `Offered(server)` → the same JSON, asked now. `Refresh()`: asks those in use whose list is old.
//! - `AddHosted(name, window)`: `window` in tokens where the person typed it, else 0.
//! - `Confirm(server, url)`: that is its address. Nothing is sent to one that the list has another address for than the
//!   person gave or confirmed ([`skyarch_models::Unsent`]).
//! - `Start(id)` and `Rest(id)`: has a model on this computer loaded, and has it let go of its memory.
//! - `SetKey(server, url, key)`: for the address `url` that the person was shown (empty for `huggingface`), keeps a server's API key (or the Hugging Face token, for `huggingface`)
//!   in the keyring; an empty key forgets it. The key passes over the session bus, as it does to the
//!   Secret Service itself.
//! - `SetPositions(name, unit)`: how a model is asked for positions on a screenshot: `thousandths`, `pixels`, or empty: as
//!   skyarch finds. `CheckPositions(name)` has it click known places on made-up screens, which takes a while and costs what
//!   its service asks for up to 36 requests, and keeps what it finds ([`skyarch_models::positions`]). `Services()` shows both.
//!
//! - `Program()` → JSON: how it is with llama.cpp, which runs them ([`crate::llama::State`]). `InstallProgram()`,
//!   `RemoveProgram()` and `StopProgram()` (gives up either) return at once; `ProgramChanged(json)` tells each change, and
//!   what came of it.
//!
//! What changes something, or asks a service with the person's key, isn't taken from what the agent started
//! ([`person`]).
//!
//! Every change shows at once in `ai.skyarch.Agent1`'s `Models`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use skyarch_models::hf::{self, Hub};
use skyarch_models::keyring::{HUGGING_FACE, Keyring};
use skyarch_models::told::{self, Wanted};
use skyarch_models::{
    Api, Catalog, Coordinates, Hosted, LOCAL, Offered, Paths, Server, Unlisted, positions,
};
use zbus::message::Header;
use zbus::{fdo, interface};

use super::person;
use crate::away::KeepsGoing;
use crate::gateway;
use crate::llama::Llama;

pub const PATH: &str = "/ai/skyarch/Models1";
pub const INTERFACE: &str = "ai.skyarch.Models1";
/// Search results returned.
const SEARCH_LIMIT: usize = 30;
/// The least time between two `Progress` signals of a job.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

/// The object on the bus.
#[derive(Debug, Default)]
pub struct Models1 {
    next: AtomicU32,
    /// Running downloads: their stop flags, by job, and what each fetches (`repo quant`).
    jobs: Jobs,
    /// What runs the models on this computer.
    program: Llama,
}

/// Running downloads by job: what each fetches (`repo quant`), and its stop flag.
type Jobs = Arc<Mutex<HashMap<u32, (String, Arc<AtomicBool>)>>>;

type Result<T> = std::result::Result<T, fdo::Error>;

fn failed(e: impl std::fmt::Display) -> fdo::Error {
    fdo::Error::Failed(e.to_string())
}

fn paths() -> Result<Paths> {
    Paths::user().map_err(failed)
}

/// A Hugging Face client, with the token from the keyring if one is kept.
fn hub() -> Hub {
    let token = Keyring::open()
        .and_then(|k| k.get(HUGGING_FACE))
        .ok()
        .flatten();
    Hub::new(token)
}

/// Runs `work` off the bus's thread.
async fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> std::result::Result<T, skyarch_models::Error> + Send + 'static,
) -> Result<T> {
    blocking::unblock(work).await.map_err(|e| match e {
        skyarch_models::Error::Invalid(why) => fdo::Error::InvalidArgs(why),
        e => failed(e),
    })
}

/// `{"models": […]}`, or `{"wrong": "key", "why": "…"}`.
fn listed(server: &Server, found: std::result::Result<Vec<Offered>, Unlisted>) -> String {
    let told = match found {
        Ok(models) => json!({ "models": models }),
        Err(why) => {
            let wrong = match why {
                Unlisted::KeyRefused | Unlisted::KeyWanted => "key",
                Unlisted::NoAnswer | Unlisted::Certificate | Unlisted::Elsewhere(_) => "address",
                Unlisted::NoList => "no_list",
                Unlisted::Failed(_) => "failed",
            };
            json!({ "wrong": wrong, "why": told::why(&why, server) })
        }
    };
    told.to_string()
}

/// Tells `Agent1` the model list changed.
fn refresh(connection: &zbus::Connection) {
    super::refresh_models(zbus::blocking::Connection::from(connection.clone()));
}

impl Models1 {
    async fn begin(&self, removes: bool, connection: &zbus::Connection) -> Result<()> {
        let program = self.program.clone();
        let bus = zbus::blocking::Connection::from(connection.clone());
        let begun = blocking::unblock(move || {
            program.begin(removes, move |state| {
                let json = serde_json::to_string(state).unwrap_or_default();
                let _ = bus.emit_signal(None::<()>, PATH, INTERFACE, "ProgramChanged", &(json,));
                if state.ended.is_some() {
                    // Whether the model in use can be asked is another matter now.
                    super::refresh_models(bus.clone());
                }
            })
        });
        begun.await.map_err(fdo::Error::Failed)
    }
}

#[interface(name = "ai.skyarch.Models1")]
impl Models1 {
    async fn search(&self, query: String) -> Result<Vec<(String, u64, u64, bool)>> {
        let repos = off_thread(move || hub().search(&query, SEARCH_LIMIT)).await?;
        Ok(repos
            .into_iter()
            .map(|r| {
                let vision = r.vision();
                (r.id, r.downloads, r.likes, vision)
            })
            .collect())
    }

    #[allow(clippy::type_complexity)]
    async fn files(&self, repo: String) -> Result<(Vec<(String, u64, u32)>, Vec<(String, u64)>)> {
        let files = off_thread(move || hub().files(&repo)).await?;
        let quants = hf::quants(&files)
            .into_iter()
            .map(|q| {
                let size = q.size();
                (q.name, size, q.files.len() as u32)
            })
            .collect();
        let projectors = hf::projectors(&files)
            .into_iter()
            .map(|f| (f.name().to_string(), f.size))
            .collect();
        Ok((quants, projectors))
    }

    async fn pull(
        &self,
        repo: String,
        quant: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<u32> {
        person::asks(&header, connection).await?;
        let what = format!("{repo} {quant}");
        let stop = Arc::new(AtomicBool::new(false));
        let job = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        {
            let mut jobs = self.jobs.lock().map_err(failed)?;
            if jobs.values().any(|(w, _)| *w == what) {
                return Err(fdo::Error::Failed(format!(
                    "{repo} {quant} is downloading already"
                )));
            }
            jobs.insert(job, (what, stop.clone()));
        }
        let jobs = self.jobs.clone();
        let bus = zbus::blocking::Connection::from(connection.clone());
        let paths = paths()?;
        std::thread::Builder::new()
            .name(format!("pull {job}"))
            .spawn(move || {
                let going = KeepsGoing::start("A model is being downloaded");
                let mut last: Option<Instant> = None;
                let pulled = hub().pull(&paths, &repo, &quant, None, None, &mut |p| {
                    let finished = p.done == p.total;
                    if finished || last.is_none_or(|t| t.elapsed() >= PROGRESS_EVERY) {
                        last = Some(Instant::now());
                        going.gets_on();
                        let _ = bus.emit_signal(
                            None::<()>,
                            PATH,
                            INTERFACE,
                            "Progress",
                            &(job, p.file, p.done, p.total),
                        );
                    }
                    !stop.load(Ordering::Relaxed)
                });
                if let Ok(mut jobs) = jobs.lock() {
                    jobs.remove(&job);
                }
                let (ok, message) = match pulled {
                    Ok(model) => (true, format!("{LOCAL}/{}", model.id)),
                    Err(e) => (false, e.to_string()),
                };
                let _ = bus.emit_signal(None::<()>, PATH, INTERFACE, "Done", &(job, ok, message));
                super::refresh_models(bus);
            })
            .map_err(failed)?;
        Ok(job)
    }

    async fn cancel(
        &self,
        job: u32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::asks(&header, connection).await?;
        let jobs = self.jobs.lock().map_err(failed)?;
        let (_, stop) = jobs
            .get(&job)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("no download {job} is running")))?;
        stop.store(true, Ordering::Relaxed);
        Ok(())
    }

    async fn import(
        &self,
        path: String,
        name: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<String> {
        person::asks(&header, connection).await?;
        let paths = paths()?;
        let model = off_thread(move || {
            let name = Some(name.as_str()).filter(|n| !n.is_empty());
            skyarch_models::local::import(&paths, &PathBuf::from(path), name, None)
        })
        .await?;
        refresh(connection);
        Ok(format!("{LOCAL}/{}", model.id))
    }

    async fn remove(
        &self,
        name: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::asks(&header, connection).await?;
        let paths = paths()?;
        off_thread(move || {
            if let Some(id) = name.strip_prefix(&format!("{LOCAL}/")) {
                skyarch_models::local::remove(&paths.models, id)?;
                return positions::forget(&paths, &name);
            }
            Catalog::change(&paths, |catalog| match catalog.remove(&name) {
                true => Ok(()),
                false => Err(skyarch_models::Error::Invalid(format!(
                    "{name} isn't in the list"
                ))),
            })
        })
        .await?;
        blocking::unblock(gateway::look_again).await;
        refresh(connection);
        Ok(())
    }

    /// The services and the models on this computer, as JSON.
    async fn services(&self) -> Result<String> {
        let paths = paths()?;
        let services = off_thread(move || skyarch_models::services::services(&paths)).await?;
        serde_json::to_string(&services).map_err(failed)
    }

    /// Forgets `server`: its key, its models, and itself if the person added it.
    async fn forget(
        &self,
        server: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        // It deletes a key, which can't be had back.
        person::decides(&header, connection).await?;
        let paths = paths()?;
        off_thread(move || skyarch_models::services::forget(&paths, &server)).await?;
        blocking::unblock(gateway::look_again).await;
        refresh(connection);
        Ok(())
    }

    /// Has the model `id` on this computer let go of its memory.
    async fn rest(
        &self,
        id: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::asks(&header, connection).await?;
        off_thread(move || skyarch_models::rest_local(&id)).await
    }

    /// Has the model `id` on this computer loaded; `Rest` is its opposite.
    async fn start(
        &self,
        id: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::asks(&header, connection).await?;
        let started = blocking::unblock(move || crate::model::start_local(&id)).await;
        started.map_err(fdo::Error::Failed)
    }

    /// The person has the model `name` asked for positions in `unit`; empty: as skyarch finds.
    async fn set_positions(
        &self,
        name: String,
        unit: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::asks(&header, connection).await?;
        let chosen = match unit.as_str() {
            "" => None,
            unit => Some(Coordinates::named(unit).ok_or_else(|| {
                fdo::Error::InvalidArgs("unit is thousandths, pixels or empty".into())
            })?),
        };
        let paths = paths()?;
        off_thread(move || positions::choose(&paths, &name, chosen)).await?;
        refresh(connection);
        Ok(())
    }

    /// Finds how the model `name` gives positions, and keeps it.
    async fn check_positions(
        &self,
        name: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        // It may cost something.
        person::decides(&header, connection).await?;
        let checked = blocking::unblock(move || crate::model::check_positions(&name)).await;
        checked.map_err(fdo::Error::Failed)?;
        refresh(connection);
        Ok(())
    }

    /// How it is with the program that runs the models on this computer, as JSON.
    async fn program(&self) -> Result<String> {
        let program = self.program.clone();
        let state = blocking::unblock(move || program.state()).await;
        serde_json::to_string(&state).map_err(failed)
    }

    /// Installs it. The system asks for an administrator's password.
    async fn install_program(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::decides(&header, connection).await?;
        self.begin(false, connection).await
    }

    /// Removes it, and leaves the models.
    async fn remove_program(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::decides(&header, connection).await?;
        self.begin(true, connection).await
    }

    async fn stop_program(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::decides(&header, connection).await?;
        self.program.stop();
        Ok(())
    }

    async fn servers(&self) -> Result<Vec<(String, String, String, bool, bool)>> {
        let paths = paths()?;
        off_thread(move || {
            let catalog = Catalog::load(&paths)?;
            let keyring = Keyring::open().ok();
            Ok(catalog
                .servers()
                .into_iter()
                .map(|s| {
                    let kept = s.key
                        && keyring
                            .as_ref()
                            .is_some_and(|k| k.standing(&s).is_ok_and(|may| may.is_ok()));
                    let api = match s.api {
                        Api::OpenAi => "openai",
                        Api::Anthropic => "anthropic",
                        Api::Gemini => "gemini",
                    };
                    (s.id, api.to_string(), s.url, s.key, kept)
                })
                .collect())
        })
        .await
    }

    /// Adds a service, or gives one another key or address, once it has given its list of models: as JSON, the models or
    /// why there are none ([`skyarch_models::told::set_up`]).
    #[allow(clippy::too_many_arguments)]
    async fn set_up(
        &self,
        server: String,
        from: String,
        url: String,
        api: String,
        key: String,
        anyway: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<String> {
        person::decides(&header, connection).await?;
        let api = match api.as_str() {
            "openai" => Some(Api::OpenAi),
            "anthropic" => Some(Api::Anthropic),
            "gemini" => Some(Api::Gemini),
            "" => None,
            _ => {
                return Err(fdo::Error::InvalidArgs(
                    "api is openai, anthropic or gemini".into(),
                ));
            }
        };
        let paths = paths()?;
        // The key is kept for an address in the list.
        crate::startup::models_agreed(&paths.catalog).map_err(fdo::Error::Failed)?;
        let wanted = Wanted {
            id: server,
            from,
            url,
            api,
            anyway,
        };
        let told = off_thread(move || {
            let found = told::set_up(&paths, &wanted, Some(&key))?;
            let server = Catalog::load(&paths)?.server(&wanted.id);
            // As it would have been.
            let server = server.unwrap_or(Server {
                id: wanted.id,
                api: api.unwrap_or(Api::OpenAi),
                url: String::new(),
                bare: false,
                key: false,
            });
            let server = Server {
                url: wanted.url,
                ..server
            };
            Ok(listed(&server, found))
        })
        .await?;
        blocking::unblock(gateway::look_again).await;
        refresh(connection);
        Ok(told)
    }

    /// Asks the services in use again for their lists, those that are old.
    async fn refresh(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::asks(&header, connection).await?;
        let paths = paths()?;
        if off_thread(move || told::refresh(&paths)).await? {
            refresh(connection);
        }
        Ok(())
    }

    /// The person says that `url` is the address of `server`, which the settings showed them.
    async fn confirm(
        &self,
        server: String,
        url: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::decides(&header, connection).await?;
        let paths = paths()?;
        off_thread(move || skyarch_models::confirm(&paths, &server, &url)).await?;
        blocking::unblock(gateway::look_again).await;
        refresh(connection);
        Ok(())
    }

    async fn add_hosted(
        &self,
        name: String,
        window: u64,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::decides(&header, connection).await?;
        let paths = paths()?;
        off_thread(move || {
            let (server, model) = name.split_once('/').ok_or_else(|| {
                skyarch_models::Error::Invalid("name the model as server/model".into())
            })?;
            Catalog::change(&paths, |catalog| {
                catalog.add_hosted(Hosted {
                    server: server.into(),
                    model: model.into(),
                    window: (window > 0).then_some(window),
                })?;
                // Kept, for when the service has it no longer.
                let title = catalog.server(server).and_then(|server| {
                    let told = told::Told::load(&paths);
                    told.of(&server)?.model(model)?.title.clone()
                });
                if let Some(title) = title {
                    catalog.titles.insert(name.clone(), title);
                }
                // The only one there is: skyarch's own agent has something to ask.
                if skyarch_models::active(&paths, catalog)?.is_none() {
                    catalog.active = Some(name.clone());
                }
                Ok(())
            })
        })
        .await?;
        refresh(connection);
        Ok(())
    }

    /// The models that `server` offers now: as JSON, them or why there are none.
    async fn offered(
        &self,
        server: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<String> {
        person::decides(&header, connection).await?;
        let paths = paths()?;
        crate::startup::models_agreed(&paths.catalog).map_err(fdo::Error::Failed)?;
        let told = off_thread(move || {
            let server = Catalog::load(&paths)?.server(&server).ok_or_else(|| {
                skyarch_models::Error::Invalid(format!("no server is named {server}"))
            })?;
            let found = told::offered(&paths, &server)?;
            Ok(listed(&server, found))
        })
        .await?;
        refresh(connection);
        Ok(told)
    }

    async fn set_key(
        &self,
        server: String,
        url: String,
        key: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> Result<()> {
        person::decides(&header, connection).await?;
        let paths = paths()?;
        // It is kept for the address in the list.
        crate::startup::models_agreed(&paths.catalog).map_err(fdo::Error::Failed)?;
        off_thread(move || {
            let catalog = Catalog::load(&paths)?;
            let known = catalog.server(&server).filter(|s| s.key);
            if server != HUGGING_FACE && known.is_none() {
                return Err(skyarch_models::Error::Invalid(format!(
                    "{server} takes no key"
                )));
            }
            // What the settings said it is given for.
            if known
                .as_ref()
                .is_some_and(|known| known.url != url.trim_end_matches('/'))
            {
                return Err(skyarch_models::Error::Invalid(format!(
                    "{server} has another address now: look again"
                )));
            }
            let keyring = Keyring::open()?;
            let key = key.trim();
            match known {
                _ if key.is_empty() => keyring.delete(&server).map(drop),
                Some(known) => keyring.set_for(&known, key),
                None => keyring.set(&server, None, key),
            }
        })
        .await?;
        blocking::unblock(gateway::look_again).await;
        Ok(())
    }

    #[zbus(signal)]
    async fn program_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        json: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn progress(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        job: u32,
        file: &str,
        done: u64,
        total: u64,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn done(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        job: u32,
        ok: bool,
        message: &str,
    ) -> zbus::Result<()>;
}
