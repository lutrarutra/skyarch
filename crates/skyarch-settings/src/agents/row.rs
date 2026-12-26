//! An agent's row: how it stands, the model it starts with, or the one button that brings it further.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Orientation, gio, glib};
use skyarch_system::agents::{
    ANTIGRAVITY, AgentOption, Agents, OPENCODE, PI, SKYARCH, SignIn, Told,
};
use skyarch_ui::{self as ui, Row, Select, Size, Toasts, Tone, Variant};

use super::details::Details;
use super::say;
use crate::logo::agent_icon_name;
use crate::pieces::{away, persons, tried, window_of};
use crate::usage::{self, Usage};

/// How long the effort slider rests before its step is sent: each one has the daemon ask every
/// agent again.
const SETTLE: Duration = Duration::from_millis(400);
/// How often it's looked at whether the limits are due to be read again.
const TICK: Duration = Duration::from_secs(60);
/// How long after the daemon says it has asked the agents a row waits for what they said, which
/// comes another way.
const TOLD: Duration = Duration::from_millis(500);
/// How many models a list may have before it can be searched.
const FEW: usize = 20;

/// What the person picked, or the daemon reports (None: the agent's own default, auto).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Picked {
    model: Option<String>,
    effort: Option<String>,
}

/// How an install goes.
#[derive(Debug, Default)]
enum Install {
    #[default]
    Idle,
    /// Asked for, its number not known yet: one that fails at once may end first, so the ends
    /// heard meanwhile are kept.
    Asked(Vec<(u32, bool, String)>),
    Running(u32),
    /// Done; the daemon is asking the agent what it offers.
    Installed,
}

/// A model's ID (none: the agent's own default), and its words.
type Choices = Vec<(Option<String>, String)>;

pub(super) struct AgentRow {
    id: String,
    agents: Arc<dyn Agents>,
    toasts: Toasts,
    root: gtk::Box,
    row: Row,
    model: gtk::Box,
    install: gtk::Button,
    sign_in: gtk::Button,
    more: gtk::Button,
    folded: gtk::Revealer,
    progress: gtk::Box,
    bar: gtk::ProgressBar,
    state: gtk::Label,
    details: Details,

    option: RefCell<AgentOption>,
    usage: RefCell<Usage>,
    /// When the limits were last asked for.
    limits_asked: Cell<Option<Instant>>,
    installing: RefCell<Install>,
    /// The person went to sign in: the agent is asked again when they come back.
    signing_in: Cell<bool>,
    asking: Cell<bool>,
    picked: RefCell<Picked>,
    model_shown: RefCell<Option<(Choices, Option<String>)>>,
    /// Counts the person's changes, and the last one the daemon answered: between the two, what
    /// it reports is older than what is picked.
    turn: Cell<u64>,
    settled: Cell<u64>,
}

impl AgentRow {
    pub(super) fn new(
        agent: &AgentOption,
        agents: &Arc<dyn Agents>,
        toasts: &Toasts,
    ) -> Rc<AgentRow> {
        let name = &agent.name;
        let model = gtk::Box::new(Orientation::Horizontal, 0);
        let install = ui::button("Install", Variant::Outline);
        ui::dress(&install, Variant::Outline, Size::Small);
        ui::speak(&install, &format!("Install {name}"));
        let sign_in = ui::button("Sign in", Variant::Solid);
        ui::dress(&sign_in, Variant::Solid, Size::Small);
        ui::speak(&sign_in, &format!("Sign in to {name}"));
        let more = ui::icon_button(
            "lucide-chevron-down-symbolic",
            &format!("More about {name}"),
        );
        if let Some(image) = more.child() {
            image.add_css_class("chevron");
        }
        let bar = ui::progress(&format!("Installing {name}"));
        let state = ui::muted("");
        let progress = ui::fold(&bar, &state);
        progress.set_visible(false);
        let row = Row::new(name, "")
            .with_icon(&agent_icon_name(&agent.id))
            .with(&model)
            .with(&install)
            .with(&sign_in)
            .with(&more)
            .under(&progress);
        let details = Details::new(agent, agents, toasts);
        let folded = ui::opener(&more, details.root());
        let root = gtk::Box::new(Orientation::Vertical, 0);
        root.append(row.root());
        root.append(&folded);
        let this = Rc::new(AgentRow {
            id: agent.id.clone(),
            agents: agents.clone(),
            toasts: toasts.clone(),
            root,
            row,
            model,
            install,
            sign_in,
            more,
            folded,
            progress,
            bar,
            state,
            details,
            option: RefCell::new(agent.clone()),
            usage: RefCell::default(),
            limits_asked: Cell::default(),
            installing: RefCell::default(),
            signing_in: Cell::default(),
            asking: Cell::default(),
            picked: RefCell::default(),
            model_shown: RefCell::default(),
            turn: Cell::default(),
            settled: Cell::default(),
        });
        this.connect();
        this
    }

    fn connect(self: &Rc<Self>) {
        let act = |button: &gtk::Button, act: fn(&Rc<AgentRow>)| {
            let this = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    act(&this);
                }
            });
        };
        act(&self.install, AgentRow::start_install);
        act(&self.sign_in, AgentRow::start_sign_in);
        act(&self.details.add_account, AgentRow::start_sign_in);
        act(&self.details.refresh, AgentRow::ask_again);
        act(&self.more, |this| this.look_at_limits());
        let this = Rc::downgrade(self);
        self.details.connect_effort(move |effort| {
            if let Some(this) = this.upgrade() {
                this.pick_effort(effort);
            }
        });
        // The limits are read when they come into view, and every few minutes while they are.
        let this = Rc::downgrade(self);
        self.root.connect_map(move |_| {
            if let Some(this) = this.upgrade() {
                this.look_at_limits();
            }
        });
        let this = Rc::downgrade(self);
        glib::timeout_add_local(TICK, move || {
            let Some(this) = this.upgrade() else {
                return glib::ControlFlow::Break;
            };
            this.look_at_limits();
            glib::ControlFlow::Continue
        });
    }

    pub(super) fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn root(&self) -> &gtk::Box {
        &self.root
    }

    pub(super) fn open(&self) {
        if !self.folded.reveals_child() {
            self.more.emit_clicked();
        }
    }

    /// Shows the agent as the daemon reports it. What the person just picked stays until the daemon
    /// has taken it.
    pub(super) fn show(self: &Rc<Self>, agent: &AgentOption) {
        let before = self.option.replace(agent.clone());
        if signed_in_since(&before, agent) {
            self.read_limits();
        }
        if agent.installed {
            *self.installing.borrow_mut() = Install::Idle;
        }
        if agent.signed_in == Some(true) && self.signing_in.replace(false) {
            say(&self.toasts, &format!("Signed in to {}.", agent.name));
        }
        if !agent.signed_out() {
            self.asking.set(false);
        }
        if self.turn.get() == self.settled.get() {
            *self.picked.borrow_mut() = Picked {
                model: agent.default_model.clone(),
                effort: agent.default_effort.clone(),
            };
        }
        self.render();
        self.show_limits();
    }

    fn render(self: &Rc<Self>) {
        let agent = self.option.borrow().clone();
        let picked = self.picked.borrow().clone();
        let idle = matches!(*self.installing.borrow(), Install::Idle);
        self.row.set_detail(&match self.asking.get() {
            true => "Asking it whether you are signed in…".to_owned(),
            false => stands(&agent),
        });
        self.install.set_visible(!agent.installed && idle);
        self.progress.set_visible(!idle);
        let sign_in = agent.installed && !agent.off && agent.is_harness() && !agent.usable();
        self.sign_in.set_visible(sign_in);
        self.sign_in.set_sensitive(!self.asking.get());
        // The same by hand.
        let by_hand = (!agent.sign_in.is_empty()).then(|| format!("Or {}", agent.sign_in));
        self.sign_in.set_tooltip_text(by_hand.as_deref());

        let choices = choices(&agent);
        self.model
            .set_visible(agent.usable() && !choices.is_empty());
        let wanted = (choices, picked.model.clone());
        if self.model_shown.borrow().as_ref() != Some(&wanted) {
            ui::clear(&self.model);
            self.model
                .append(&self.select(&wanted.0, wanted.1.as_deref()));
            *self.model_shown.borrow_mut() = Some(wanted);
        }
        let levels = efforts(&agent, picked.model.as_deref());
        self.details.show(&agent, &levels, picked.effort.as_deref());
    }

    fn select(self: &Rc<Self>, choices: &Choices, chosen: Option<&str>) -> gtk::Widget {
        // The agent's default has no ID of its own: an empty one here.
        let models: Vec<(&str, &str)> = choices
            .iter()
            .map(|(id, words)| (id.as_deref().unwrap_or_default(), words.as_str()))
            .collect();
        let spoken = format!("Model for {}", self.option.borrow().name);
        let select = match models.len() > FEW {
            true => Select::searchable(&spoken),
            false => Select::new(&spoken),
        };
        select.set_choices(&models);
        // None when the one that is set isn't listed any more: another shown for it would be wrong,
        // and couldn't be picked.
        let chosen = chosen.unwrap_or_default();
        let listed = models.iter().any(|(id, _)| *id == chosen);
        select.choose(listed.then_some(chosen));
        // One of the person's own by its exact name, which the list may not have.
        let exact = |id: &str| id.strip_prefix("skyarch/").map(str::to_owned);
        let root = select.root();
        root.set_tooltip_text(exact(chosen).as_deref());
        let (this, shown) = (Rc::downgrade(self), root.downgrade());
        select.connect_chosen(move |id| {
            if let Some(root) = shown.upgrade() {
                root.set_tooltip_text(exact(id).as_deref());
            }
            if let Some(this) = this.upgrade() {
                this.pick_model(Some(id.to_owned()).filter(|id| !id.is_empty()));
            }
        });
        select.root().clone()
    }

    fn pick_model(self: &Rc<Self>, model: Option<String>) {
        let levels = efforts(&self.option.borrow(), model.as_deref());
        {
            let mut picked = self.picked.borrow_mut();
            if picked.model == model {
                return;
            }
            // An effort the new model doesn't take goes back to auto.
            picked.effort = picked.effort.take().filter(|e| levels.contains(e));
            picked.model.clone_from(&model);
        }
        // The list shows it already; the slider follows the model.
        if let Some(shown) = self.model_shown.borrow_mut().as_mut() {
            shown.1 = model;
        }
        self.render();
        self.send_after(Duration::ZERO);
    }

    fn pick_effort(self: &Rc<Self>, effort: Option<String>) {
        self.picked.borrow_mut().effort = effort;
        self.send_after(SETTLE);
    }

    /// Sends what is picked once `rest` has passed without another change.
    fn send_after(self: &Rc<Self>, rest: Duration) {
        let turn = self.turn.get() + 1;
        self.turn.set(turn);
        let this = Rc::downgrade(self);
        glib::timeout_add_local_once(rest, move || {
            if let Some(this) = this.upgrade()
                && this.turn.get() == turn
            {
                this.send(turn);
            }
        });
    }

    fn send(self: &Rc<Self>, turn: u64) {
        let (picked, id) = (self.picked.borrow().clone(), self.id.clone());
        let (agents, toasts) = (self.agents.clone(), self.toasts.clone());
        let before = self.option.borrow().default_model.clone();
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let sent = picked.clone();
            let here = |model: &str| model.trim_start_matches("skyarch/").starts_with("local/");
            let takes_here = picked.model != before && picked.model.as_deref().is_some_and(here);
            let done = tried(toasts, move || {
                let model = sent.model.unwrap_or_default();
                let effort = sent.effort.unwrap_or_default();
                if id != SKYARCH {
                    return agents.set_defaults(&id, &model, &effort);
                }
                // The model of skyarch's own agent is kept apart from the others'.
                if before.as_deref() != Some(&model) {
                    agents.use_model(&model)?;
                }
                agents.set_defaults(&id, "", &effort)
            })
            .await;
            let Some(this) = this.upgrade() else { return };
            if this.turn.get() != turn {
                return;
            }
            this.settled.set(turn);
            {
                let mut agent = this.option.borrow_mut();
                match done {
                    true => {
                        agent.default_model = picked.model;
                        agent.default_effort = picked.effort;
                    }
                    false => {
                        *this.picked.borrow_mut() = Picked {
                            model: agent.default_model.clone(),
                            effort: agent.default_effort.clone(),
                        }
                    }
                }
            }
            this.render();
            if done && takes_here {
                crate::local::offer(&this.root, &this.agents, &this.toasts);
            }
        });
    }

    // What it has used.

    pub(super) fn show_usage(&self, usage: &Usage) {
        *self.usage.borrow_mut() = usage.clone();
        self.show_limits();
    }

    fn show_limits(&self) {
        let usage = self.usage.borrow();
        let signed_in = self.option.borrow().signed_in;
        self.details.usage.show(
            usage
                .account(&self.id)
                .and_then(|account| usage::account_view(account, signed_in, usage::now())),
            usage::spend_view(&usage.spend, &self.id),
        );
    }

    /// Brings the times up to date, and has the limits read again if that was a while ago; only
    /// while the person can see them.
    fn look_at_limits(&self) {
        let window = window_of(&self.root);
        let seen = self.folded.reveals_child()
            && self.root.is_mapped()
            && window.is_some_and(|window| !window.is_suspended());
        if !seen {
            return;
        }
        self.show_limits();
        let due = {
            let (usage, agent) = (self.usage.borrow(), self.option.borrow());
            let since = self.limits_asked.get().map(|at| at.elapsed().as_secs());
            agent.installed
                && !agent.off
                && agent.is_harness()
                && usage::read_again(usage.account(&self.id), agent.signed_in, since)
        };
        if due {
            self.read_limits();
        }
    }

    fn read_limits(&self) {
        if self.id == SKYARCH {
            return;
        }
        self.limits_asked.set(Some(Instant::now()));
        let (agents, id) = (self.agents.clone(), self.id.clone());
        // Why it couldn't is said where the limits are.
        glib::spawn_future_local(away(move || agents.read_limits(&id)));
    }

    /// Has the daemon ask every agent again; what changed comes by itself.
    fn ask_again(self: &Rc<Self>) {
        self.read_limits();
        let agents = self.agents.clone();
        let button = self.details.refresh.clone();
        ui::set_busy(&button, true);
        let asked = tried(self.toasts.clone(), move || agents.refresh());
        glib::spawn_future_local(async move {
            if !asked.await {
                ui::set_busy(&button, false);
            }
        });
    }

    /// The window has the focus again: the person may have signed in meanwhile.
    pub(super) fn came_back(self: &Rc<Self>) {
        if !self.signing_in.get() || self.asking.replace(true) {
            return;
        }
        self.render();
        let agents = self.agents.clone();
        let asked = tried(self.toasts.clone(), move || agents.refresh());
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if !asked.await
                && let Some(this) = this.upgrade()
            {
                this.asking.set(false);
                this.render();
            }
        });
    }

    /// The daemon isn't there, and its installs neither.
    pub(super) fn gone(self: &Rc<Self>) {
        *self.installing.borrow_mut() = Install::Idle;
        self.asking.set(false);
        ui::set_busy(&self.details.refresh, false);
        self.render();
    }

    /// Takes in what the daemon says about the agents, this one or not.
    pub(super) fn told(self: &Rc<Self>, told: &Told) {
        let running = match *self.installing.borrow() {
            Install::Running(job) => Some(job),
            _ => None,
        };
        match told {
            Told::Asked => {
                ui::set_busy(&self.details.refresh, false);
                let this = Rc::downgrade(self);
                glib::timeout_add_local_once(TOLD, move || {
                    if let Some(this) = this.upgrade() {
                        this.asking.set(false);
                        this.render();
                    }
                });
            }
            Told::Installing { job, done, total } if running == Some(*job) => {
                match *total {
                    0 => self.bar.pulse(),
                    total => self.bar.set_fraction(*done as f64 / total as f64),
                }
                self.state.set_text(&how_far(*done, *total));
            }
            Told::Installed { job, ok, message } => {
                if running == Some(*job) {
                    self.install_ended(*ok, message);
                } else if let Install::Asked(ended) = &mut *self.installing.borrow_mut() {
                    ended.push((*job, *ok, message.clone()));
                }
            }
            _ => {}
        }
    }

    // Installing.

    pub(super) fn is_installing(&self) -> bool {
        let installing = self.installing.borrow();
        matches!(*installing, Install::Asked(_) | Install::Running(_))
    }

    fn start_install(self: &Rc<Self>) {
        let Some(parent) = window_of(&self.root) else {
            return;
        };
        let this = Rc::downgrade(self);
        let name = self.option.borrow().name.clone();
        let maker = maker(&self.id);
        let dialog = persons(ui::Dialog::new(
            &parent,
            &format!("Install {name}?"),
            &format!(
                "It is {maker}'s agent, and works with a plan or key of your own. {maker}'s own release is \
                 downloaded, checked, and kept in a folder of skyarch's in your home folder."
            ),
        ));
        dialog.add_cancel("Cancel");
        let install = dialog.add_action("Install", Variant::Solid);
        let shown = dialog.clone();
        install.connect_clicked(move |_| {
            shown.close();
            if let Some(this) = this.upgrade() {
                this.install();
            }
        });
        dialog.present();
    }

    fn install(self: &Rc<Self>) {
        *self.installing.borrow_mut() = Install::Asked(Vec::new());
        self.bar.set_fraction(0.0);
        self.state.set_text("Starting…");
        self.render();
        let (agents, id) = (self.agents.clone(), self.id.clone());
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let started = away(move || agents.install(&id)).await;
            let Some(this) = this.upgrade() else { return };
            match started {
                Some(Ok(job)) => {
                    let before = this.installing.replace(Install::Running(job));
                    if let Install::Asked(ended) = before
                        && let Some((_, ok, message)) = ended.into_iter().find(|(j, ..)| *j == job)
                    {
                        this.install_ended(ok, &message);
                    }
                }
                Some(Err(error)) => this.install_ended(false, &error.to_string()),
                None => this.install_ended(false, ""),
            }
        });
    }

    fn install_ended(self: &Rc<Self>, ok: bool, message: &str) {
        let name = self.option.borrow().name.clone();
        if ok {
            *self.installing.borrow_mut() = Install::Installed;
            self.bar.set_fraction(1.0);
            self.state.set_text("Installed. Asking it what it offers…");
        } else {
            *self.installing.borrow_mut() = Install::Idle;
            let failed = format!("{name} wasn't installed: {message}");
            self.toasts.show(&failed, Tone::Bad);
        }
        self.render();
    }

    // Signing in.

    fn start_sign_in(self: &Rc<Self>) {
        let buttons = [self.sign_in.clone(), self.details.add_account.clone()];
        buttons
            .iter()
            .for_each(|button| button.set_sensitive(false));
        let (agents, id) = (self.agents.clone(), self.id.clone());
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let how = away(move || agents.sign_in(&id)).await;
            buttons.iter().for_each(|button| button.set_sensitive(true));
            let Some(this) = this.upgrade() else { return };
            match how {
                Some(Ok(SignIn::Browser(url))) => this.open_page(&url),
                Some(Ok(SignIn::Terminal(command))) => this.open_terminal(command).await,
                Some(Err(error)) => this.toasts.show(&error.to_string(), Tone::Bad),
                None => {}
            }
        });
    }

    async fn open_terminal(self: &Rc<Self>, command: Vec<String>) {
        if crate::terminal::run(command).await {
            self.signing_in.set(true);
            let words = "Sign in in the terminal that opened, then come back here.";
            say(&self.toasts, words);
        } else {
            let words = "No terminal could be opened to sign in.";
            self.toasts.show(words, Tone::Bad);
        }
    }

    fn open_page(self: &Rc<Self>, url: &str) {
        let window = window_of(&self.root);
        let this = Rc::downgrade(self);
        gtk::UriLauncher::new(url).launch(window.as_ref(), gio::Cancellable::NONE, move |opened| {
            let Some(this) = this.upgrade() else { return };
            match opened {
                Ok(()) => {
                    this.signing_in.set(true);
                    say(&this.toasts, "Sign in in the browser, then come back here.");
                }
                Err(e) => {
                    let words = format!("The browser didn't open: {}", e.message());
                    this.toasts.show(&words, Tone::Bad);
                }
            }
        });
    }
}

/// Who makes the agent.
pub(super) fn maker(agent: &str) -> &'static str {
    match agent {
        skyarch_system::agents::CLAUDE_CODE => "Anthropic",
        skyarch_system::agents::CODEX => "OpenAI",
        PI => "Earendil",
        OPENCODE => "Anomaly",
        ANTIGRAVITY => "Google",
        _ => "its maker",
    }
}

/// How it stands, in a line.
fn stands(agent: &AgentOption) -> String {
    if !agent.installed {
        return "Not installed".into();
    }
    if agent.off {
        return "Turned off".into();
    }
    if !agent.is_harness() {
        return match agent.models.is_empty() {
            true => {
                "Part of the desktop. It needs a model: add one under API models or Local model."
            }
            false => "Part of the desktop",
        }
        .into();
    }
    if agent.error.is_some() {
        return "It couldn't be asked what it offers".into();
    }
    let shared = agent.models.iter().any(|model| model.shared);
    match (agent.signed_in, &agent.account) {
        (Some(true), Some(account)) => format!("Signed in, {account}"),
        (Some(true), None) => "Signed in".into(),
        (Some(false), _) if shared => "Uses your API and local models".into(),
        (Some(false), _) => "Not signed in".into(),
        (None, _) => "It didn't say whether it is signed in".into(),
    }
}

/// Whether the person has signed in since `before`, or to another account: its limits are others. Also
/// when it only wasn't known before, since one agent never says that nobody is signed in. A row begins
/// with what the daemon first says, so this isn't so at each start.
fn signed_in_since(before: &AgentOption, now: &AgentOption) -> bool {
    let another =
        before.account.is_some() && now.account.is_some() && before.account != now.account;
    now.signed_in == Some(true) && (before.signed_in != Some(true) || another)
}

/// How far an install is: after the download it is checked and unpacked, without a count.
fn how_far(done: u64, total: u64) -> String {
    match total {
        0 => glib::format_size(done).to_string(),
        total if done >= total => "Checking and installing it…".into(),
        total => {
            let (done, total) = (glib::format_size(done), glib::format_size(total));
            format!("{done} of {total}")
        }
    }
}

/// The agent's own default, first, then its models; skyarch's own has only its models. Claude Code
/// lists its default as a model of its own, which the first choice already is. Antigravity's is one
/// skyarch chose.
fn choices(agent: &AgentOption) -> Choices {
    let own = |m: &skyarch_system::agents::AgentModel| m.default && m.id == "default";
    let named = |m: &skyarch_system::agents::AgentModel| {
        let name = match (agent.is_harness(), m.name.rsplit_once('/')) {
            // `local/Qwen3-VL-4B`: where it is from is said on the pages of the models.
            (false, Some((_, last))) => last.to_owned(),
            _ if m.name.is_empty() => m.id.clone(),
            // Its own list may have a model of the same name, paid another way.
            _ if m.shared => m.label(),
            _ => m.name.clone(),
        };
        (Some(m.id.clone()), name)
    };
    if !agent.is_harness() {
        return agent.models.iter().map(named).collect();
    }
    let mut choices = Vec::new();
    // Signed out, its own default wouldn't answer.
    if !agent.signed_out() {
        let marked = agent.models.iter().find(|m| m.default && !own(m));
        let default = match marked {
            Some(model) if agent.id == ANTIGRAVITY => format!("{} (skyarch's default)", model.name),
            Some(model) => format!("Its default ({})", model.name),
            None => "Its default".to_owned(),
        };
        choices.push((None, default));
    }
    choices.extend(agent.models.iter().filter(|m| !own(m)).map(named));
    choices
}

/// The efforts of `model`, or of the agent's own default without one.
fn efforts(agent: &AgentOption, model: Option<&str>) -> Vec<String> {
    let of = match model {
        Some(id) => agent.models.iter().find(|m| m.id == id),
        None => agent
            .models
            .iter()
            .find(|m| m.default)
            .or_else(|| agent.models.first()),
    };
    of.map(|m| m.efforts.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use skyarch_system::agents::AgentModel;

    use super::*;

    fn model(id: &str, name: &str, efforts: &[&str], default: bool) -> AgentModel {
        AgentModel {
            id: id.into(),
            name: name.into(),
            efforts: efforts.iter().map(|&e| e.into()).collect(),
            default,
            ..AgentModel::default()
        }
    }

    fn harness(id: &str, signed_in: Option<bool>, models: Vec<AgentModel>) -> AgentOption {
        AgentOption {
            id: id.into(),
            name: id.into(),
            installed: true,
            signed_in,
            models,
            ..AgentOption::default()
        }
    }

    #[test]
    fn the_agents_own_default_comes_first_once() {
        let claude = harness(
            "claude-code",
            Some(true),
            vec![
                model("default", "Default", &["low", "high"], true),
                model("opus", "Opus 5.6", &["low"], false),
            ],
        );
        let words: Vec<_> = choices(&claude)
            .into_iter()
            .map(|(_, words)| words)
            .collect();
        assert_eq!(words, ["Its default", "Opus 5.6"]);
        assert_eq!(efforts(&claude, None), ["low", "high"]);
        assert_eq!(efforts(&claude, Some("opus")), ["low"]);
        let codex = harness("codex", Some(true), vec![model("gpt", "GPT", &[], true)]);
        assert_eq!(choices(&codex)[0], (None, "Its default (GPT)".into()));
        let google = harness(ANTIGRAVITY, None, vec![model("g", "Gemini", &[], true)]);
        assert_eq!(choices(&google)[0].1, "Gemini (skyarch's default)");
    }

    #[test]
    fn signed_out_only_models_that_answer_are_offered() {
        let codex = harness(
            "codex",
            Some(false),
            vec![model("mine", "Mine", &[], false)],
        );
        assert_eq!(choices(&codex), [(Some("mine".into()), "Mine".into())]);
        assert!(codex.usable());
        assert!(!harness("codex", Some(false), Vec::new()).usable());
    }

    #[test]
    fn a_row_says_how_its_agent_stands() {
        let mut agent = harness("codex", Some(true), Vec::new());
        assert_eq!(stands(&agent), "Signed in");
        agent.account = Some("ChatGPT Plus".into());
        assert_eq!(stands(&agent), "Signed in, ChatGPT Plus");
        agent.signed_in = Some(false);
        assert_eq!(stands(&agent), "Not signed in");
        agent.models.push(AgentModel {
            shared: true,
            ..AgentModel::default()
        });
        assert_eq!(stands(&agent), "Uses your API and local models");
        agent.off = true;
        assert_eq!(stands(&agent), "Turned off");
        agent.installed = false;
        assert_eq!(stands(&agent), "Not installed");
    }

    #[test]
    fn another_account_or_a_sign_in_is_noticed() {
        let agent = |signed_in: Option<bool>, account: Option<&str>| AgentOption {
            signed_in,
            account: account.map(str::to_owned),
            ..AgentOption::default()
        };
        let (out, unknown) = (agent(Some(false), None), agent(None, None));
        let (one, two) = (agent(Some(true), Some("a")), agent(Some(true), Some("b")));
        assert!(signed_in_since(&out, &one));
        assert!(signed_in_since(&unknown, &one));
        assert!(signed_in_since(&one, &two));
        assert!(!signed_in_since(&one, &one));
        assert!(!signed_in_since(&one, &out));
    }

    #[test]
    fn after_the_download_it_is_checked() {
        assert_eq!(how_far(2, 2), "Checking and installing it…");
        assert!(how_far(1_000_000, 2_000_000).contains(" of "));
    }
}
