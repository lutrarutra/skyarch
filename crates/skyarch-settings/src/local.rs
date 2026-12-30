//! The models on this computer: the one that runs, those that are here, and getting more.
//!
//! They run in skyarch's own model server (`skyarch-llama.service`), which loads one when it's asked
//! and lets go of it after a while. Every agent that works with it can use them.

mod find;
mod program;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Orientation, gio, glib};
use program::ProgramPart;
pub use program::{offer, said_of};
use skyarch_setup::models::{Fit, Memory, SUGGESTIONS, Suggestion};
use skyarch_system::Error;
use skyarch_system::agents::{
    Agents, Daemon, HUGGING_FACE, LOCAL, Loaded, Service, ServiceModel, Told,
};
use skyarch_ui::{self as ui, DownloadRow, Got, Row, Size, Toasts, Tone, Variant, Wanted};

use crate::api::{ask_secret, facts, refresh_lists, works_with};
use crate::pieces::{Following, Place, Rows, away, follow, keep, tried, window_of};
use crate::positions;

const ICON: &str = "lucide-hard-drive-symbolic";
/// How often it's looked at what runs, while the page is seen.
const LOOK: Duration = Duration::from_secs(4);
/// How long a model may take to be loaded before its row stops saying so.
const LOADS_WITHIN: Duration = Duration::from_secs(90);

/// The page. Keep it for as long as it's shown.
pub struct LocalPage {
    place: Place,
    agents: Arc<dyn Agents>,
    toasts: Toasts,
    program: Rc<ProgramPart>,
    running: gtk::Box,
    running_row: Row,
    /// The button that asks how the running one clicks, and of which model it is.
    running_clicks: gtk::Box,
    running_model: RefCell<Option<ServiceModel>>,
    memory: gtk::LevelBar,
    memory_words: gtk::Label,
    stop: gtk::Button,
    here_heading: gtk::Label,
    here: Rows<(ServiceModel, bool)>,
    coming: gtk::Box,
    suggestions: Rows<&'static Suggestion>,
    suggestions_heading: gtk::Label,
    import: gtk::Button,
    service: RefCell<Service>,
    loaded: RefCell<Option<Loaded>>,
    /// The model that is being loaded, and since when.
    starting: RefCell<Option<(String, Instant)>>,
    jobs: RefCell<BTreeMap<u32, Job>>,
    /// Downloads that ended before it was known whose they are, while one is asked for.
    ended: RefCell<Vec<(u32, bool, String)>>,
    asking: Cell<u32>,
    following: RefCell<Vec<Following>>,
}

/// A download, under way or ended badly.
struct Job {
    row: DownloadRow,
    /// Its repository and size, to try it again; none of one that was begun elsewhere.
    of: Option<(String, String)>,
    running: bool,
}

impl std::fmt::Debug for LocalPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalPage").finish_non_exhaustive()
    }
}

impl LocalPage {
    pub fn new(toasts: &Toasts) -> Rc<LocalPage> {
        LocalPage::with(Arc::new(Daemon::default()), toasts)
    }

    /// One that shows other models than the daemon's.
    pub fn with(agents: Arc<dyn Agents>, toasts: &Toasts) -> Rc<LocalPage> {
        let page = gtk::Box::new(Orientation::Vertical, 12);
        page.append(&ui::muted(
            "A model on this computer costs nothing to use, and what you ask it stays here. It starts by \
             itself when an agent asks it, and one runs at a time.",
        ));
        let program = ProgramPart::new(&agents, toasts);
        page.append(program.first());

        let running = gtk::Box::new(Orientation::Vertical, 12);
        running.append(&ui::heading("Running now"));
        let memory = ui::meter("Memory it uses");
        let memory_words = ui::muted("");
        let used = gtk::Box::new(Orientation::Vertical, 6);
        used.append(&memory);
        used.append(&memory_words);
        let stop = small("Stop", "Stop the model that runs");
        stop.set_tooltip_text(Some(
            "It lets go of its memory, and starts again when it's asked",
        ));
        let running_clicks = gtk::Box::new(Orientation::Horizontal, 0);
        let running_row = Row::new("", "")
            .with_icon(ICON)
            .with(&ui::badge("Running", Tone::Good))
            .with(&stop)
            .with(&running_clicks)
            .under(&used);
        let list = ui::list();
        list.append(running_row.root());
        running.append(&list);
        running.set_visible(false);
        page.append(&running);

        let here_heading = ui::heading("On this computer");
        page.append(&here_heading);
        let here = Rows::new();
        page.append(here.list());
        let coming = ui::list();
        coming.set_visible(false);
        page.append(&coming);

        let suggestions_heading = ui::heading("A good start");
        page.append(&suggestions_heading);
        let suggestions = Rows::new();
        page.append(suggestions.list());

        page.append(&ui::heading("Get another"));
        let more = ui::list();
        let find = Row::new(
            "Find a model",
            "Search Hugging Face, where most free models are",
        )
        .with_icon("lucide-search-symbolic")
        .into_button(|_| {});
        more.append(&find);
        let import = Row::new("Use a file you have", "A model in the GGUF format")
            .with_icon("lucide-folder-open-symbolic")
            .into_button(|_| {});
        more.append(&import);
        let token = Row::new(
            "Hugging Face token",
            "Only for models whose terms you have to accept there",
        )
        .with_icon("lucide-key-round-symbolic")
        .into_button(|_| {});
        more.append(&token);
        page.append(&more);
        page.append(program.last());

        let this = Rc::new(LocalPage {
            place: Place::new(&page),
            agents,
            toasts: toasts.clone(),
            program,
            running,
            running_row,
            running_clicks,
            running_model: RefCell::default(),
            memory,
            memory_words,
            stop,
            here_heading,
            here,
            coming,
            suggestions,
            suggestions_heading,
            import,
            service: RefCell::default(),
            loaded: RefCell::default(),
            starting: RefCell::default(),
            jobs: RefCell::default(),
            ended: RefCell::default(),
            asking: Cell::default(),
            following: RefCell::default(),
        });
        this.connect(&find, &token);
        this.place.connect_again(&this, LocalPage::follow);
        refresh_lists(this.place.root(), &this.agents);
        this.follow();
        this
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    /// Whether a model is being downloaded.
    pub fn is_busy(&self) -> bool {
        self.jobs.borrow().values().any(|job| job.running)
    }

    fn connect(self: &Rc<Self>, find: &gtk::Button, token: &gtk::Button) {
        let act = |button: &gtk::Button, act: fn(&Rc<LocalPage>)| {
            let this = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    act(&this);
                }
            });
        };
        act(find, LocalPage::find);
        act(token, LocalPage::ask_token);
        act(&self.import, LocalPage::choose_file);
        act(&self.stop, LocalPage::stop);
        let this = Rc::downgrade(self);
        self.place.root().connect_map(move |_| {
            if let Some(this) = this.upgrade() {
                this.look();
                // It may have come or gone in a terminal meanwhile.
                this.program.read();
            }
        });
    }

    fn follow(self: &Rc<Self>) {
        let (this, agents) = (Rc::downgrade(self), self.agents.clone());
        let opened = keep(async move {
            let told = away(move || agents.follow()).await;
            let Some(this) = this.upgrade() else { return };
            match told {
                Some(Ok(told)) => {
                    let news = follow(&this, told, LocalPage::told);
                    this.following.borrow_mut().push(news);
                }
                Some(Err(error)) => this.show_error(&error),
                None => {}
            }
        });
        let this = Rc::downgrade(self);
        let looks = keep(async move {
            loop {
                glib::timeout_future(LOOK).await;
                let Some(this) = this.upgrade() else { return };
                this.look();
            }
        });
        *self.following.borrow_mut() = vec![opened, looks];
        self.program.read();
    }

    fn told(self: &Rc<Self>, told: Told) {
        match told {
            Told::Agents(Err(error)) => self.show_error(&error),
            Told::Models(..) => self.read(),
            Told::Downloading {
                job,
                file,
                done,
                total,
            } => self.downloading(job, &file, done, total),
            Told::Program(program) => self.program.told(program),
            Told::Downloaded { job, ok, message } => self.downloaded(job, ok, &message),
            _ => {}
        }
    }

    fn read(self: &Rc<Self>) {
        let (this, agents) = (Rc::downgrade(self), self.agents.clone());
        glib::spawn_future_local(async move {
            let services = away(move || agents.services()).await;
            let Some(this) = this.upgrade() else { return };
            match services {
                Some(Ok(services)) => {
                    let local = services.into_iter().find(|service| service.id == LOCAL);
                    *this.service.borrow_mut() = local.unwrap_or_default();
                    this.show();
                }
                Some(Err(error)) => this.show_error(&error),
                None => {}
            }
        });
    }

    fn show_error(&self, error: &Error) {
        // Its downloads went with it.
        for (_, job) in std::mem::take(&mut *self.jobs.borrow_mut()) {
            self.coming.remove(job.row.root());
        }
        self.coming.set_visible(false);
        self.place.show_error(ICON, error);
    }

    fn show(self: &Rc<Self>) {
        self.place.show_page();
        let models = self.service.borrow().models.clone();
        let size = models.iter().filter_map(|model| model.size).sum();
        self.program.set_models(models.len(), size);
        let all = Memory::here().map_or_else(
            || SUGGESTIONS.iter().collect(),
            |memory| memory.suggestions(),
        );
        let missing: Vec<&'static Suggestion> = all
            .into_iter()
            .filter(|one| !models.iter().any(|model| is_of(&model.model, one)))
            .filter(|one| !self.is_coming(one))
            .collect();
        self.suggestions_heading.set_visible(!missing.is_empty());
        self.suggestions.list().set_visible(!missing.is_empty());
        self.suggestions
            .show(missing, |one| self.suggestion_row(one).upcast());
        self.show_here();
        self.show_running();
    }

    /// The models that are here, but for the one that runs, which has its place above.
    fn show_here(self: &Rc<Self>) {
        let running = self.loaded.borrow().as_ref().map(|one| one.model.clone());
        let starting = self
            .starting
            .borrow()
            .as_ref()
            .map(|(name, _)| name.clone());
        let models: Vec<(ServiceModel, bool)> = self
            .service
            .borrow()
            .models
            .iter()
            .filter(|model| running.as_ref() != Some(&model.name))
            .map(|model| (model.clone(), starting.as_ref() == Some(&model.name)))
            .collect();
        self.here_heading.set_visible(!models.is_empty());
        self.here.list().set_visible(!models.is_empty());
        self.here.show(models, |(model, starts)| {
            self.model_row(model, *starts).upcast()
        });
    }

    /// Whether it is being downloaded, or is to be tried again.
    fn is_coming(&self, one: &Suggestion) -> bool {
        let jobs = self.jobs.borrow();
        jobs.values().any(|job| {
            job.of
                .as_ref()
                .is_some_and(|(repository, quant)| repository == one.repo && quant == one.quant)
        })
    }

    fn model_row(self: &Rc<Self>, model: &ServiceModel, starts: bool) -> gtk::Box {
        let mut about: Vec<String> = model.exact().map(str::to_owned).into_iter().collect();
        if let Some(size) = model.size {
            about.push(glib::format_size(size).to_string());
        }
        if model.vision == Some(true) {
            about.push("sees pictures".to_owned());
        }
        let known = facts(None, &model.about, model.vision);
        if !known.is_empty() {
            about.push(known);
        }
        let this = Rc::downgrade(self);
        let name = model.name.clone();
        let spoken = format!("Delete {}", model.shown());
        let remove = ui::confirm_button("lucide-trash-2-symbolic", "Delete", &spoken, move || {
            if let Some(this) = this.upgrade() {
                this.remove(&name);
            }
        });
        let start = small("Start", &format!("Start {}", model.shown()));
        start.set_tooltip_text(Some("Load it now, so that its first answer comes sooner"));
        ui::set_busy(&start, starts);
        let (this, name) = (Rc::downgrade(self), model.name.clone());
        start.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.start(&name);
            }
        });
        let row = Row::new(model.shown(), &about.join(", "))
            .with(&start)
            .with(&self.clicks_button(model))
            .with(&remove);
        row.root().clone()
    }

    /// Asks how `model` is told to click.
    fn clicks_button(self: &Rc<Self>, model: &ServiceModel) -> gtk::Button {
        let this = Rc::downgrade(self);
        positions::button(model, true, &self.agents, move || {
            if let Some(this) = this.upgrade() {
                this.read();
            }
        })
    }

    fn remove(self: &Rc<Self>, name: &str) {
        let (agents, name) = (self.agents.clone(), name.to_owned());
        let done = tried(self.toasts.clone(), move || agents.remove_model(&name));
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let worked = done.await;
            if let Some(this) = this.upgrade() {
                if !worked {
                    // Its button would still ask.
                    this.here.doubt();
                }
                this.read();
            }
        });
    }

    fn suggestion_row(self: &Rc<Self>, one: &'static Suggestion) -> gtk::Box {
        let get = small("Download", &format!("Download {}", one.name));
        let this = Rc::downgrade(self);
        get.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.download(one.repo, one.quant);
            }
        });
        let mut row = Row::new(one.name, &about(one));
        if let Some(memory) = Memory::here() {
            let (words, tone) = match memory.fits(one) {
                Fit::Fits => ("Fits this computer", Tone::Good),
                Fit::Tight => ("Little room left here", Tone::Warning),
                Fit::Slow => ("Slow on this computer", Tone::Warning),
                Fit::TooLarge => ("Too large for this computer", Tone::Bad),
            };
            row = row.with(&ui::badge(words, tone));
        }
        row.with(&get).root().clone()
    }

    // What runs.

    /// Looks at what runs, while the page is seen.
    fn look(self: &Rc<Self>) {
        let seen = self.place.root().is_mapped()
            && window_of(self.place.root()).is_some_and(|window| !window.is_suspended());
        if !seen {
            return;
        }
        let (this, agents) = (Rc::downgrade(self), self.agents.clone());
        glib::spawn_future_local(async move {
            let loaded = away(move || agents.loaded()).await;
            // Not to be asked: the page says so itself.
            if let (Some(this), Some(Ok(loaded))) = (this.upgrade(), loaded) {
                let is = |name: &str| loaded.as_ref().is_some_and(|one| one.model == name);
                let done =
                    |(name, since): &(String, Instant)| is(name) || since.elapsed() > LOADS_WITHIN;
                let starts = this
                    .starting
                    .borrow()
                    .as_ref()
                    .is_some_and(|one| !done(one));
                if !starts {
                    this.starting.take();
                }
                *this.loaded.borrow_mut() = loaded;
                this.show_here();
                this.show_running();
            }
        });
    }

    fn show_running(self: &Rc<Self>) {
        let loaded = self.loaded.borrow();
        self.running.set_visible(loaded.is_some());
        let Some(loaded) = loaded.as_ref() else {
            return;
        };
        let service = self.service.borrow();
        let known = service.models.iter().find(|one| one.name == loaded.model);
        let name = loaded.model.strip_prefix("local/");
        let name = known.map_or(name.unwrap_or(&loaded.model), ServiceModel::shown);
        self.running_row.set_name(name);
        if *self.running_model.borrow() != known.cloned() {
            ui::clear(&self.running_clicks);
            if let Some(model) = known {
                self.running_clicks.append(&self.clicks_button(model));
            }
            *self.running_model.borrow_mut() = known.cloned();
        }
        let exact = known.and_then(ServiceModel::exact);
        let works = works_with(&service);
        self.running_row.set_detail(&match exact {
            Some(exact) => format!("{exact}. {works}"),
            None => works,
        });
        let rests = "It rests after 15 minutes without a question.";
        self.memory_words
            .set_text(&match (loaded.memory, loaded.of) {
                (Some(memory), Some(of)) => format!(
                    "Uses {} of {} of memory. {rests}",
                    glib::format_size(memory),
                    glib::format_size(of)
                ),
                (Some(memory), None) => {
                    format!("Uses {} of memory. {rests}", glib::format_size(memory))
                }
                _ => rests.to_owned(),
            });
        let share = loaded.memory.zip(loaded.of).filter(|(_, of)| *of > 0);
        self.memory.set_visible(share.is_some());
        if let Some((memory, of)) = share {
            self.memory
                .set_value((memory as f64 / of as f64).clamp(0.0, 1.0));
        }
    }

    fn start(self: &Rc<Self>, name: &str) {
        if self.program.is_missing() {
            self.offer();
            return;
        }
        *self.starting.borrow_mut() = Some((name.to_owned(), Instant::now()));
        self.show_here();
        let agents = self.agents.clone();
        let model = name.strip_prefix("local/").unwrap_or(name).to_owned();
        let done = tried(self.toasts.clone(), move || agents.start(&model));
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let started = done.await;
            if let Some(this) = this.upgrade() {
                if !started {
                    this.starting.take();
                    this.show_here();
                }
                this.look();
            }
        });
    }

    fn stop(self: &Rc<Self>) {
        let Some(model) = self.loaded.borrow().as_ref().map(|one| one.model.clone()) else {
            return;
        };
        let agents = self.agents.clone();
        let model = model.strip_prefix("local/").unwrap_or(&model).to_owned();
        let done = tried(self.toasts.clone(), move || agents.rest(&model));
        ui::set_busy(&self.stop, true);
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            done.await;
            if let Some(this) = this.upgrade() {
                ui::set_busy(&this.stop, false);
                this.look();
            }
        });
    }

    /// Offers the program for a model that was just taken.
    fn offer(&self) {
        drop(offer(self.place.root(), &self.agents, &self.toasts));
    }

    // Getting more.

    fn find(self: &Rc<Self>) {
        if let Some(parent) = window_of(self.place.root()) {
            let this = Rc::downgrade(self);
            find::model(&parent, &self.agents, move |repository, quant| {
                if let Some(this) = this.upgrade() {
                    this.download(repository, quant);
                }
            });
        }
    }

    fn ask_token(self: &Rc<Self>) {
        let Some(parent) = window_of(self.place.root()) else {
            return;
        };
        let toasts = self.toasts.clone();
        ask_secret(
            &parent,
            (
                "Hugging Face token",
                "It is kept in this computer's keyring, and used for downloads alone.",
            ),
            ("Token", "You make one in your settings at huggingface.co."),
            (HUGGING_FACE, "", &self.agents),
            move || toasts.show("The token is kept.", Tone::Good),
        );
    }

    fn choose_file(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("GGUF models"));
        filter.add_pattern("*.gguf");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Use a model you have");
        dialog.set_filters(Some(&filters));
        let this = Rc::downgrade(self);
        let window = window_of(self.place.root());
        dialog.open(window.as_ref(), gio::Cancellable::NONE, move |chosen| {
            let path = chosen.ok().and_then(|file| file.path());
            if let (Some(this), Some(path)) = (this.upgrade(), path) {
                this.import(path.to_string_lossy().into_owned());
            }
        });
    }

    fn import(self: &Rc<Self>, path: String) {
        self.import.set_sensitive(false);
        self.toasts
            .show("Copying it… a large file takes a while.", Tone::Plain);
        let agents = self.agents.clone();
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let imported = away(move || agents.import(&path)).await;
            let Some(this) = this.upgrade() else { return };
            this.import.set_sensitive(true);
            match imported {
                Some(Ok(name)) => {
                    let name = name.strip_prefix("local/").unwrap_or(&name).to_owned();
                    this.toasts
                        .show(&format!("{name} is on this computer."), Tone::Good);
                    this.read();
                    this.offer();
                }
                Some(Err(error)) => this.toasts.show(&error.to_string(), Tone::Bad),
                None => {}
            }
        });
    }

    /// Downloads a model of Hugging Face; its row shows how far it is.
    pub fn download(self: &Rc<Self>, repository: &str, quant: &str) {
        let of = (repository.to_owned(), quant.to_owned());
        // A try at the same that ended badly gives way to this one.
        let stale: Vec<u32> = {
            let jobs = self.jobs.borrow();
            let same = jobs
                .iter()
                .filter(|(_, job)| !job.running && job.of.as_ref() == Some(&of));
            same.map(|(id, _)| *id).collect()
        };
        stale.into_iter().for_each(|id| self.forget_job(id));
        self.asking.set(self.asking.get() + 1);
        let (agents, asked) = (self.agents.clone(), of.clone());
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let started = away(move || agents.download(&asked.0, &asked.1)).await;
            let Some(this) = this.upgrade() else { return };
            this.asking.set(this.asking.get().saturating_sub(1));
            match started {
                Some(Ok(job)) => {
                    // The daemon's first word on it may have come before its number.
                    this.forget_job(job);
                    this.add_job(job, &title(&of.0, &of.1), Some(of));
                    // One who has models already knows of it.
                    if this.service.borrow().models.is_empty() {
                        this.offer();
                    }
                    let ended = this
                        .ended
                        .borrow()
                        .iter()
                        .find(|(j, ..)| *j == job)
                        .cloned();
                    if let Some((_, ok, message)) = ended {
                        this.downloaded(job, ok, &message);
                    }
                }
                Some(Err(error)) => this.toasts.show(&error.to_string(), Tone::Bad),
                None => {}
            }
            if this.asking.get() == 0 {
                this.ended.borrow_mut().clear();
            }
        });
    }

    fn add_job(self: &Rc<Self>, job: u32, title: &str, of: Option<(String, String)>) {
        let row = DownloadRow::new(title, "");
        row.show(Got::Part { done: 0, total: 0 }, false);
        let this = Rc::downgrade(self);
        row.connect_wanted(move |wanted| {
            let Some(this) = this.upgrade() else { return };
            match wanted {
                Wanted::Stop => {
                    let agents = this.agents.clone();
                    let done = tried(this.toasts.clone(), move || agents.cancel_download(job));
                    glib::spawn_future_local(done);
                }
                Wanted::Get => {
                    let jobs = this.jobs.borrow();
                    let of = jobs.get(&job).and_then(|job| job.of.clone());
                    drop(jobs);
                    match of {
                        Some((repository, quant)) => this.download(&repository, &quant),
                        None => this.forget_job(job),
                    }
                }
                Wanted::Use | Wanted::Remove => {}
            }
        });
        self.coming.append(row.root());
        self.coming.set_visible(true);
        let running = true;
        self.jobs.borrow_mut().insert(job, Job { row, of, running });
        self.show();
    }

    fn forget_job(&self, job: u32) {
        if let Some(gone) = self.jobs.borrow_mut().remove(&job) {
            self.coming.remove(gone.row.root());
        }
        self.coming.set_visible(!self.jobs.borrow().is_empty());
    }

    /// One that was begun elsewhere shows too.
    fn downloading(self: &Rc<Self>, job: u32, file: &str, done: u64, total: u64) {
        if !self.jobs.borrow().contains_key(&job) {
            self.add_job(job, file, None);
        }
        if let Some(job) = self.jobs.borrow().get(&job) {
            job.row.show(Got::Part { done, total }, false);
        }
    }

    fn downloaded(self: &Rc<Self>, job: u32, ok: bool, message: &str) {
        if self.asking.get() > 0 {
            self.ended.borrow_mut().push((job, ok, message.to_owned()));
        }
        if ok {
            if self.jobs.borrow().contains_key(&job) {
                self.forget_job(job);
                self.toasts
                    .show("The model is on this computer.", Tone::Good);
            }
            self.read();
            return;
        }
        if let Some(job) = self.jobs.borrow_mut().get_mut(&job) {
            job.running = false;
            job.row.show(Got::No, false);
            let words = match message.starts_with("stopped") {
                true => "Stopped. Downloading it again goes on where it stopped.".to_owned(),
                false => skyarch_system::agents::said(message),
            };
            job.row.set_error(Some(&words));
        }
    }
}

fn small(text: &str, spoken: &str) -> gtk::Button {
    let button = ui::button(text, Variant::Outline);
    ui::dress(&button, Variant::Outline, Size::Small);
    ui::speak(&button, spoken);
    button
}

/// A repository's name for people: `Qwen3-VL-4B-Instruct (Q8_0)`.
fn title(repository: &str, quant: &str) -> String {
    format!("{} ({quant})", base(repository))
}

/// `Qwen3-VL-4B-Instruct` of `Qwen/Qwen3-VL-4B-Instruct-GGUF`.
fn base(repository: &str) -> &str {
    let name = repository.rsplit('/').next().unwrap_or(repository);
    name.strip_suffix("-GGUF").unwrap_or(name)
}

/// What a suggestion is good for, and what it takes.
fn about(one: &Suggestion) -> String {
    format!(
        "{} Takes {} of memory while it runs. {} to download.",
        one.about,
        glib::format_size(one.takes()),
        glib::format_size(one.files)
    )
}

/// Whether the model here is the suggested one, by the name that its download gives it.
fn is_of(model: &str, one: &Suggestion) -> bool {
    model == format!("{}-{}", base(one.repo), one.quant)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_suggestion_that_is_here_is_known_by_its_name() {
        let one = &SUGGESTIONS[1];
        assert!(is_of("Qwen3-VL-4B-Instruct-Q8_0", one));
        assert!(!is_of("Qwen3-VL-4B-Instruct-Q4_K_M", one));
        assert_eq!(title(one.repo, one.quant), "Qwen3-VL-4B-Instruct (Q8_0)");
    }
}
