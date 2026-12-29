//! The models skyarch's own agent asks: which one a request gets, its connection, and the memory
//! local models share.
//!
//! - **Which one:** the model chosen for the chat, else the active one (`skyarch models use`).
//!   With no models in the list, the server at `SKYARCH_MODEL_URL` (default
//!   `http://127.0.0.1:8080`) and `SKYARCH_MODEL` (default: the first the server lists). A model
//!   chosen for a chat is that one or an error, never another in its place: what is on the screen
//!   may be meant for a local model only.
//! - **One connection a model**, kept, so chats on different models don't reconnect in turn.
//! - **Local models share the memory**, which holds one of them (`--models-max 1` in
//!   skyarch-llama.service). A request keeps its local model until it ends: a request for another
//!   local model meanwhile is refused, saying why. Otherwise each turn of the two would unload the
//!   other's model and load its own, which takes longer than the turn. Between requests a model is
//!   given up for the next without asking.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use skyarch_model::{ChatClient, Effort, Error, Profile, Reply, Turn, TurnModel};
use skyarch_models::{Choice, LOCAL, Paths, positions};

use crate::meter;
use crate::route::Own;

/// How long the local model server may take to answer once started. It loads no model for that.
const LOCAL_START: Duration = Duration::from_secs(15);
/// How often it is asked meanwhile.
const LOCAL_POLL: Duration = Duration::from_millis(200);
/// The largest window, in tokens, that whole pictures and long files are too much for.
const LITTLE: u64 = 32_768;

/// What a request asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    /// The model chosen for its chat, as `server/model`. None: the active one.
    pub model: Option<String>,
    /// `low` … `max`. None: auto, the model's own default.
    pub effort: Option<String>,
}

/// The models connected, and the local ones in use.
#[derive(Debug, Default)]
pub struct Models(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    /// One a model. The choice is `None` for `SKYARCH_MODEL_URL`'s.
    connected: Vec<(Option<Choice>, Arc<dyn TurnModel>)>,
    /// The local model each running request keeps, by name.
    local: Vec<String>,
}

/// A model for one request, kept until the request ends.
#[derive(Debug)]
pub struct Model {
    models: Arc<Models>,
    choice: Option<Choice>,
    client: Arc<dyn TurnModel>,
    effort: Option<Effort>,
    /// Whether it was chosen for the chat.
    own: bool,
    /// Keeps a local model loaded; let go of when dropped.
    _loaded: Option<Loaded>,
}

/// A local model kept in memory for a request.
#[derive(Debug)]
pub struct Loaded {
    models: Arc<Models>,
    name: String,
}

impl Drop for Loaded {
    fn drop(&mut self) {
        let mut state = self.models.state();
        if let Some(at) = state.local.iter().position(|name| *name == self.name) {
            state.local.swap_remove(at);
        }
    }
}

impl Models {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The model for a request that is skyarch's own agent's to answer, as `own` says, connected.
    /// There is no other way to a model (see [`crate::route`]). Starts the local model server if it needs it, which takes
    /// seconds: not to be called with the seat held.
    pub fn open(self: &Arc<Self>, own: &Own) -> Result<Model, String> {
        let wanted = own.wanted();
        let paths = Paths::user().map_err(|e| e.to_string())?;
        crate::startup::models_agreed(&paths.catalog)?;
        let choice = pick(&paths, wanted)?;
        let mut loaded = None;
        if let Some(choice) = choice.as_ref().filter(|c| c.server.id == LOCAL) {
            loaded = Some(self.keep_loaded(&choice.name)?);
            wake_local().map_err(|e| format!("{} can't be asked: {e}", choice.name))?;
        }
        let client = self.client(choice.as_ref(), || connect(choice.as_ref()))?;
        Ok(Model {
            models: self.clone(),
            effort: effort(choice.as_ref(), wanted),
            choice,
            client,
            own: wanted.model.is_some(),
            _loaded: loaded,
        })
    }

    /// The connection for `choice`, made with `connect` if there is none, or if its server's
    /// address changed.
    fn client(
        &self,
        choice: Option<&Choice>,
        connect: impl FnOnce() -> Result<Arc<dyn TurnModel>, String>,
    ) -> Result<Arc<dyn TurnModel>, String> {
        let kept = |state: &State| {
            state
                .connected
                .iter()
                .find(|(c, _)| c.as_ref() == choice)
                .map(|(_, client)| client.clone())
        };
        if let Some(client) = kept(&self.state()) {
            return Ok(client);
        }
        // Not under the lock: the keyring may ask the user to unlock it.
        let client = connect()?;
        let mut state = self.state();
        if let Some(client) = kept(&state) {
            return Ok(client);
        }
        let name = choice.map(|c| &c.name);
        state
            .connected
            .retain(|(c, _)| c.as_ref().map(|c| &c.name) != name);
        state.connected.push((choice.cloned(), client.clone()));
        Ok(client)
    }

    /// Keeps the local model `name` (`local/Qwen4-35B`) for a request of another agent, and has its server answer,
    /// which takes seconds: not to be called with the seat held.
    pub fn keep_local(self: &Arc<Self>, name: &str) -> Result<Loaded, String> {
        let loaded = self.keep_loaded(name)?;
        wake_local().map_err(|e| format!("{name} can't be asked: {e}"))?;
        Ok(loaded)
    }

    /// Keeps the local model `name` for a request, unless another request keeps another one.
    fn keep_loaded(self: &Arc<Self>, name: &str) -> Result<Loaded, String> {
        let mut state = self.state();
        if let Some(other) = state.local.iter().find(|other| *other != name) {
            return Err(format!(
                "{name} can't be loaded now: another chat is working with {other}, and one local \
                 model at a time is kept in memory. Ask again when it is done, or pick {other} \
                 for this chat."
            ));
        }
        state.local.push(name.to_owned());
        Ok(Loaded {
            models: self.clone(),
            name: name.to_owned(),
        })
    }

    /// Lets go of the connection for `choice`: the next request makes a new one.
    fn forget(&self, choice: Option<&Choice>) {
        self.state().connected.retain(|(c, _)| c.as_ref() != choice);
    }
}

impl Models {
    /// Makes these the daemon's, which [`start_local`] looks at.
    pub fn are_the_daemons(self: &Arc<Self>) {
        let _ = DAEMONS.set(Arc::downgrade(self));
    }
}

impl Model {
    pub fn profile(&self) -> &Profile {
        self.client.profile()
    }

    /// Its full name (`local/Qwen4-35B`), or its server's name for it where the list is empty.
    pub fn name(&self) -> &str {
        match &self.choice {
            Some(choice) => &choice.name,
            None => &self.profile().model,
        }
    }

    /// Whether it sees pictures: known of the models on this computer, and where its service says it.
    pub fn sees(&self) -> Option<bool> {
        let choice = self.choice.as_ref()?;
        if choice.server.id != LOCAL {
            return choice.about.pictures;
        }
        let paths = Paths::user().ok()?;
        let catalog = skyarch_models::Catalog::load(&paths).ok()?;
        let models = skyarch_models::list(&paths, &catalog).ok()?;
        models.into_iter().find(|m| m.name == choice.name)?.vision
    }

    /// Whether it can be sent a PDF.
    pub fn reads_pdfs(&self) -> bool {
        let reads = |c: &Choice| c.about.pdf.unwrap_or_else(|| c.server.reads_pdfs());
        self.choice.as_ref().is_some_and(reads)
    }

    /// Whether what it reads takes its time, as it runs on this computer or near it, or whether it can't have much
    /// before it.
    pub fn is_small(&self) -> bool {
        let little = |c: &Choice| c.about.window.is_some_and(|window| window <= LITTLE);
        self.choice
            .as_ref()
            .is_none_or(|c| !c.server.is_cloud() || little(c))
    }

    /// The effort to ask with: one the model takes, or none.
    pub fn effort(&self) -> Option<Effort> {
        self.effort
    }

    /// Asks the model.
    pub fn turn(&self, turn: &Turn<'_>) -> Result<Reply, String> {
        self.client.turn(turn).map_err(|e| {
            if matches!(e, Error::Server { status: 401, .. }) {
                // Its key was refused: the next request reads it from the keyring again.
                self.models.forget(self.choice.as_ref());
            }
            match self.choice.as_ref().filter(|_| self.own) {
                Some(choice) => failure(choice, &e),
                None => e.to_string(),
            }
        })
    }
}

/// Why the model chosen for a chat gave no reply, in words for that chat.
fn failure(choice: &Choice, error: &Error) -> String {
    match error {
        Error::Unreachable { server } => format!(
            "{}, chosen for this chat, isn't answering at {server}. No other model was asked: try \
             again later, or pick another one.",
            choice.name
        ),
        other => format!("{}: {other}", choice.name),
    }
}

/// The model to ask: the one chosen for the chat, which must be in the list, else the active one.
/// None: there are no models in the list.
fn pick(paths: &Paths, wanted: &Wanted) -> Result<Option<Choice>, String> {
    let unreadable = |e| format!("the model list: {e}");
    match &wanted.model {
        Some(name) => skyarch_models::named(paths, name)
            .map_err(unreadable)?
            .map(Some)
            .ok_or_else(|| {
                format!(
                    "{name}, chosen for this chat, is no longer in the model list. No other model \
                     was asked: pick another one."
                )
            }),
        None => skyarch_models::chosen(paths).map_err(unreadable),
    }
}

/// The effort wanted, if the model takes it. One it doesn't take is auto: the default effort holds
/// whichever model is active.
fn effort(choice: Option<&Choice>, wanted: &Wanted) -> Option<Effort> {
    let choice = choice?;
    let effort = Effort::named(wanted.effort.as_deref()?)?;
    skyarch_models::efforts_told(&choice.server, &choice.model, &choice.about)
        .contains(&effort)
        .then_some(effort)
}

fn connect(choice: Option<&Choice>) -> Result<Arc<dyn TurnModel>, String> {
    if let Some(choice) = choice {
        // What a cloud model costs is kept; one on this computer or its network costs nothing.
        let meter = choice
            .server
            .is_cloud()
            .then(|| meter::of_server(&choice.server.id));
        return skyarch_models::connect(choice, meter)
            .map(Arc::from)
            .map_err(|e| e.to_string());
    }
    let url = std::env::var("SKYARCH_MODEL_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".into());
    Ok(Arc::new(match std::env::var("SKYARCH_MODEL") {
        Ok(model) => ChatClient::new(&url, &model),
        Err(_) => ChatClient::discover(&url).map_err(|e| e.to_string())?,
    }))
}

/// The daemon's models, for what isn't a request.
static DAEMONS: OnceLock<Weak<Models>> = OnceLock::new();

/// Has the local model `id` loaded, before anything is asked of it; not while a chat works with another. It
/// returns before that is done.
pub fn start_local(id: &str) -> Result<(), String> {
    let name = format!("{LOCAL}/{id}");
    let models = DAEMONS.get().and_then(Weak::upgrade);
    let _kept = match models {
        Some(models) => Some(models.keep_local(&name)?),
        None => {
            wake_local()?;
            None
        }
    };
    skyarch_models::load_local(id).map_err(|e| e.to_string())
}

/// The longest a check of how a model gives positions may take.
const CHECK_WITHIN: Duration = Duration::from_secs(600);

/// Has the model `name` click known places, asked in thousandths and in pixels, and keeps what it hits: how it is asked
/// from then on, unless the person chose. A local one is loaded for it; not while a chat works with another.
pub fn check_positions(name: &str) -> Result<(), String> {
    let paths = Paths::user().map_err(|e| e.to_string())?;
    crate::startup::models_agreed(&paths.catalog)?;
    let choice = skyarch_models::named(&paths, name)
        .map_err(|e| format!("the model list: {e}"))?
        .ok_or_else(|| format!("{name} isn't in the model list"))?;
    let mut _kept = None;
    if choice.server.id == LOCAL {
        match DAEMONS.get().and_then(Weak::upgrade) {
            Some(models) => _kept = Some(models.keep_local(name)?),
            None => wake_local()?,
        }
    }
    let asked = |coordinates| {
        let choice = Choice {
            coordinates,
            ..choice.clone()
        };
        connect(Some(&choice)).map_err(skyarch_models::Error::Invalid)
    };
    let began = Instant::now();
    let checked = positions::check(asked, |_| began.elapsed() < CHECK_WITHIN);
    let checked = checked.map_err(|e| format!("{name}: {e}"))?;
    positions::found(&paths, name, checked).map_err(|e| e.to_string())
}

/// The model on this computer that a chat works with now.
pub fn local_in_use() -> Option<String> {
    let models = DAEMONS.get().and_then(Weak::upgrade)?;
    let state = models.state();
    state.local.first().cloned()
}

const NO_LLAMA: &str = "a model on this computer needs llama.cpp, which isn't installed. It is installed in \
                        Settings, Local model";

/// Has the local model server answer: started if it doesn't.
fn wake_local() -> Result<(), String> {
    let answers = || skyarch_models::available(&skyarch_models::local_server()).is_ok();
    if answers() {
        return Ok(());
    }
    // Installed only where somebody wanted it.
    if !crate::llama::is_here() {
        return Err(NO_LLAMA.into());
    }
    skyarch_models::start_local_server()
        .map_err(|e| format!("the local model server didn't start: {e}"))?;
    let until = Instant::now() + LOCAL_START;
    while Instant::now() < until {
        thread::sleep(LOCAL_POLL);
        if answers() {
            return Ok(());
        }
    }
    Err(format!(
        "the local model server isn't answering ({})",
        skyarch_models::LOCAL_UNIT
    ))
}

#[cfg(test)]
mod tests {
    use skyarch_models::{Catalog, Hosted};

    use super::*;

    /// A list with two local models and two hosted ones, in a folder of its own.
    struct List {
        root: std::path::PathBuf,
        paths: Paths,
    }

    impl List {
        fn new(name: &str, active: Option<&str>) -> List {
            let root =
                std::env::temp_dir().join(format!("skyarch-model-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let paths = Paths::under(&root);
            for id in ["Big", "Small"] {
                let folder = paths.models.join(id);
                std::fs::create_dir_all(&folder).unwrap();
                std::fs::write(folder.join("weights.gguf"), b"GGUF").unwrap();
            }
            let mut catalog = Catalog::default();
            for (server, model) in [
                ("anthropic", "claude-opus-5-6"),
                ("anthropic", "claude-haiku-4-5"),
            ] {
                catalog
                    .add_hosted(Hosted {
                        server: server.into(),
                        model: model.into(),
                        window: None,
                    })
                    .unwrap();
            }
            catalog.active = active.map(str::to_owned);
            catalog.save(&paths).unwrap();
            List { root, paths }
        }

        fn pick(&self, model: Option<&str>) -> Result<Option<String>, String> {
            let wanted = Wanted {
                model: model.map(str::to_owned),
                effort: None,
            };
            pick(&self.paths, &wanted).map(|choice| choice.map(|c| c.name))
        }

        fn choice(&self, name: &str) -> Choice {
            skyarch_models::named(&self.paths, name).unwrap().unwrap()
        }
    }

    impl Drop for List {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn client(model: &str) -> Arc<dyn TurnModel> {
        Arc::new(ChatClient::new("http://127.0.0.1:1", model))
    }

    #[test]
    fn a_chats_model_comes_before_the_active_one() {
        let list = List::new("order", Some("anthropic/claude-opus-5-6"));
        assert_eq!(
            list.pick(Some("local/Small")).unwrap().as_deref(),
            Some("local/Small")
        );
        assert_eq!(
            list.pick(None).unwrap().as_deref(),
            Some("anthropic/claude-opus-5-6")
        );
        let list = List::new("order-none", None);
        assert_eq!(list.pick(None).unwrap().as_deref(), Some("local/Big"));
    }

    #[test]
    fn a_chats_model_that_is_gone_is_an_error_not_another_model() {
        let list = List::new("gone", Some("anthropic/claude-opus-5-6"));
        for gone in ["local/Gone", "anthropic/gone", "nowhere/x", "Small"] {
            let why = list.pick(Some(gone)).unwrap_err();
            assert!(why.contains(gone) && why.contains("no longer"), "{why}");
        }
    }

    /// `choice` for a request, as [`Models::open`] gives it, asked at `url`.
    fn model(models: &Arc<Models>, choice: &Choice, url: &str, own: bool) -> Model {
        let client = models
            .client(Some(choice), || {
                Ok(Arc::new(ChatClient::new(url, &choice.model)))
            })
            .unwrap();
        Model {
            models: models.clone(),
            choice: Some(choice.clone()),
            client,
            effort: None,
            own,
            _loaded: None,
        }
    }

    fn ask(model: &Model) -> Result<Reply, String> {
        model.turn(&Turn {
            instructions: "i",
            text: "t".into(),
            image: None,
            files: &[],
            schema: &serde_json::json!({ "type": "object" }),
            max_tokens: 10,
            effort: None,
        })
    }

    #[test]
    fn a_chats_model_that_is_down_says_which_and_that_no_other_was_asked() {
        let list = List::new("down", Some("anthropic/claude-opus-5-6"));
        let models = Arc::new(Models::default());
        let choice = list.choice("local/Small");
        // Nothing listens on port 1.
        let why = ask(&model(&models, &choice, "http://127.0.0.1:1", true)).unwrap_err();
        assert!(
            why.contains("local/Small") && why.contains("No other model"),
            "{why}"
        );
    }

    #[test]
    fn a_refused_key_is_read_again_for_the_next_request() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\n\
                  content-length: 2\r\nconnection: close\r\n\r\n{}",
            );
        });
        let list = List::new("refused", None);
        let models = Arc::new(Models::default());
        let choice = list.choice("anthropic/claude-opus-5-6");
        let model = model(&models, &choice, &url, true);
        assert_eq!(models.state().connected.len(), 1);
        let why = ask(&model).unwrap_err();
        assert!(
            why.contains("claude-opus-5-6") && why.contains("401"),
            "{why}"
        );
        assert!(models.state().connected.is_empty());
        server.join().unwrap();
    }

    #[test]
    fn each_model_is_connected_once() {
        let list = List::new("once", None);
        let models = Models::default();
        let (small, opus) = (
            list.choice("local/Small"),
            list.choice("anthropic/claude-opus-5-6"),
        );
        let mut connections = 0;
        for choice in [&small, &opus, &small, &opus, &small] {
            let client = models
                .client(Some(choice), || {
                    connections += 1;
                    Ok(client(&choice.model))
                })
                .unwrap();
            assert_eq!(client.profile().model, choice.model);
        }
        assert_eq!(connections, 2);
        // A failed connection isn't kept, and doesn't disturb the others.
        let haiku = list.choice("anthropic/claude-haiku-4-5");
        assert!(
            models
                .client(Some(&haiku), || Err("no key".into()))
                .is_err()
        );
        assert_eq!(models.state().connected.len(), 2);
        // A server that moved is connected again, in place of the old connection.
        let mut moved = small.clone();
        moved.server.url = "http://127.0.0.1:2".into();
        models.client(Some(&moved), || Ok(client("moved"))).unwrap();
        assert_eq!(models.state().connected.len(), 2);
        // After its key was refused, too.
        models.forget(Some(&opus));
        assert_eq!(models.state().connected.len(), 1);
    }

    #[test]
    fn a_local_model_in_use_isnt_unloaded_for_another() {
        let models = Arc::new(Models::default());
        let one = models.keep_loaded("local/Small").unwrap();
        let two = models.keep_loaded("local/Small").unwrap();
        let why = models.keep_loaded("local/Big").unwrap_err();
        assert!(
            why.contains("local/Big") && why.contains("local/Small"),
            "{why}"
        );
        drop(one);
        assert!(models.keep_loaded("local/Big").is_err(), "one still runs");
        drop(two);
        assert!(models.keep_loaded("local/Big").is_ok());
        assert!(models.state().local.is_empty());
    }

    #[test]
    fn an_effort_goes_only_to_a_model_that_takes_it() {
        let list = List::new("effort", None);
        let asked = |model: &str, level: Option<&str>| {
            let wanted = Wanted {
                model: Some(model.into()),
                effort: level.map(str::to_owned),
            };
            effort(Some(&list.choice(model)), &wanted)
        };
        let opus = "anthropic/claude-opus-5-6";
        assert_eq!(asked(opus, Some("max")), Some(Effort::Max));
        assert_eq!(asked(opus, None), None);
        assert_eq!(asked(opus, Some("minimal")), None);
        assert_eq!(asked(opus, Some("enormous")), None);
        assert_eq!(asked("anthropic/claude-haiku-4-5", Some("low")), None);
        assert_eq!(asked("local/Small", Some("low")), None);
        let wanted = Wanted {
            model: None,
            effort: Some("low".into()),
        };
        assert_eq!(effort(None, &wanted), None);
    }
}
