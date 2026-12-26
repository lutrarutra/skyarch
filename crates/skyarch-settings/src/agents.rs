//! The agents: which one answers new chats, the model each starts with, signing in and out, and
//! what they have used. A row for each; the rest of it folds out under it.
//!
//! The daemon keeps all of it ([`skyarch_system::agents`]). What a chat's own picker changes is for that chat
//! alone (docs/architecture.md, "The agent setting").

mod details;
mod row;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{Orientation, glib};
use skyarch_system::Error;
use skyarch_system::agents::{AgentOption, Agents, Daemon, Listed, ModelOption, SKYARCH, Told};
use skyarch_ui::{self as ui, Row, Select, Toasts, Tone};

use crate::pieces::{Following, Place, away, follow, keep, tried};
use crate::usage::Usage;
use row::AgentRow;

const ICON: &str = "lucide-bot-symbolic";
/// What skyarch has in the agents' terminal programs, said where a person would look.
const TELLS: &str = "The bar shows how each agent in your terminal stands. For that, Claude Code and OpenCode tell skyarch \
     when they have answered and when they go on, but not what is said. skyarch's package has a hook and a plugin for them in \
     /etc; your own settings of them aren't touched.";

/// The page. Keep it for as long as it's shown.
pub struct AgentsPage {
    place: Place,
    agents: Arc<dyn Agents>,
    toasts: Toasts,
    default: Select,
    developer: Select,
    /// Its row, whose words say why there is nothing to choose.
    develops: Row,
    list: gtk::Box,
    rows: RefCell<Vec<Rc<AgentRow>>>,
    listed: RefCell<Listed>,
    /// The models of skyarch's own agent, and the one it uses.
    models: RefCell<(Vec<ModelOption>, String)>,
    usage: RefCell<Usage>,
    /// The agent to unfold, asked for before there were any.
    wanted: RefCell<Option<String>>,
    /// Whether the window it's in is watched for the person coming back.
    watched: Cell<bool>,
    following: RefCell<Vec<Following>>,
}

impl std::fmt::Debug for AgentsPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentsPage").finish_non_exhaustive()
    }
}

impl AgentsPage {
    pub fn new(toasts: &Toasts) -> Rc<AgentsPage> {
        AgentsPage::with(Arc::new(Daemon::default()), toasts)
    }

    /// One that shows other agents than the daemon's.
    pub fn with(agents: Arc<dyn Agents>, toasts: &Toasts) -> Rc<AgentsPage> {
        let page = gtk::Box::new(Orientation::Vertical, 12);
        page.append(&ui::muted(
            "Choose the model each agent starts with. You can still change it in a chat.",
        ));
        let default = Select::new("Agent for new chats");
        let first = ui::list();
        first.append(
            Row::new("New chats", "The agent that answers them")
                .with(default.root())
                .root(),
        );
        let developer = Select::new("Default agent for development");
        let develops = Row::new("Default agent for development", "").with(developer.root());
        first.append(develops.root());
        page.append(&first);
        let list = ui::list();
        page.append(&list);
        page.append(&ui::muted(TELLS));
        let this = Rc::new(AgentsPage {
            place: Place::new(&page),
            agents,
            toasts: toasts.clone(),
            default,
            developer,
            develops,
            list,
            rows: RefCell::default(),
            listed: RefCell::default(),
            models: RefCell::default(),
            usage: RefCell::default(),
            wanted: RefCell::default(),
            watched: Cell::default(),
            following: RefCell::default(),
        });
        let asked = Rc::downgrade(&this);
        this.default.connect_chosen(move |id| {
            if let Some(this) = asked.upgrade() {
                this.answer_with(id);
            }
        });
        let asked = Rc::downgrade(&this);
        this.developer.connect_chosen(move |which| {
            if let Some(this) = asked.upgrade() {
                this.develop_with(which);
            }
        });
        let shown = Rc::downgrade(&this);
        this.place.root().connect_map(move |_| {
            if let Some(this) = shown.upgrade() {
                this.watch_window();
            }
        });
        this.place.connect_again(&this, AgentsPage::follow);
        this.follow();
        this
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    /// Whether one is being installed.
    pub fn is_busy(&self) -> bool {
        self.rows.borrow().iter().any(|row| row.is_installing())
    }

    /// Unfolds the row of the agent `id`, now or once the daemon has said which there are.
    pub fn open(&self, id: &str) {
        if self.rows.borrow().is_empty() {
            self.wanted.replace(Some(id.to_owned()));
        }
        for row in self.rows.borrow().iter().filter(|row| row.id() == id) {
            row.open();
        }
    }

    fn follow(self: &Rc<Self>) {
        let (this, agents) = (Rc::downgrade(self), self.agents.clone());
        let opened = keep(async move {
            let told = away(move || agents.follow()).await;
            let Some(this) = this.upgrade() else { return };
            match told {
                Some(Ok(told)) => {
                    let news = follow(&this, told, AgentsPage::told);
                    this.following.borrow_mut().push(news);
                }
                Some(Err(error)) => this.show_error(&error),
                None => {}
            }
        });
        *self.following.borrow_mut() = vec![opened];
    }

    fn told(self: &Rc<Self>, told: Told) {
        match &told {
            Told::Agents(Ok(listed)) => {
                *self.listed.borrow_mut() = listed.clone();
                self.show();
            }
            Told::Agents(Err(error)) => self.show_error(error),
            Told::Models(models, active) => {
                *self.models.borrow_mut() = (models.clone(), active.clone());
                self.show();
            }
            Told::Usage { limits, spend } => {
                *self.usage.borrow_mut() = Usage::parse(limits, spend);
                for row in self.rows.borrow().iter() {
                    row.show_usage(&self.usage.borrow());
                }
            }
            Told::Asked | Told::Installing { .. } | Told::Installed { .. } => {
                for row in self.rows.borrow().iter() {
                    row.told(&told);
                }
            }
            Told::Program(program) if self.place.root().is_mapped() => {
                crate::local::said_of(program, &self.toasts);
            }
            Told::Program(_) | Told::Downloading { .. } | Told::Downloaded { .. } => {}
        }
    }

    fn show_error(&self, error: &Error) {
        // Its installs went with it.
        for row in self.rows.borrow().iter() {
            row.gone();
        }
        self.place.show_error(ICON, error);
    }

    fn show(self: &Rc<Self>) {
        let listed = self.listed.borrow().clone();
        if listed.agents.is_empty() {
            return;
        }
        self.place.show_page();
        let answers: Vec<(&str, &str)> = listed
            .agents
            .iter()
            .filter(|agent| agent.usable() || agent.id == listed.default)
            .map(|agent| (agent.id.as_str(), agent.name.as_str()))
            .collect();
        self.default.set_choices(&answers);
        self.default.choose(Some(&listed.default));

        self.show_developers(&listed.agents);

        let same = {
            let rows = self.rows.borrow();
            let before = rows.iter().map(|row| row.id());
            before.eq(listed.agents.iter().map(|agent| agent.id.as_str()))
        };
        if !same {
            ui::clear(&self.list);
            let make = |agent: &AgentOption| {
                let row = AgentRow::new(agent, &self.agents, &self.toasts);
                self.list.append(row.root());
                row.show_usage(&self.usage.borrow());
                row
            };
            let rows = listed.agents.iter().map(make).collect();
            *self.rows.borrow_mut() = rows;
        }
        let models = self.models.borrow();
        for (row, agent) in self.rows.borrow().iter().zip(&listed.agents) {
            // The daemon says which model skyarch's own has apart from the agents.
            let mut agent = agent.clone();
            if agent.id == SKYARCH {
                agent.default_model = Some(models.1.clone()).filter(|name| !name.is_empty());
            }
            row.show(&agent);
        }
        drop(models);
        if let Some(wanted) = self.wanted.take() {
            self.open(&wanted);
        }
    }

    fn show_developers(&self, agents: &[AgentOption]) {
        let choices = developers(agents);
        let chosen = agents.iter().find_map(|agent| {
            let own = agent.terminal.develops?;
            Some(which(&agent.id, own))
        });
        self.develops.set_detail(match (choices.len(), &chosen) {
            (0, _) => "None is installed yet. Install one below",
            (_, None) => "Not chosen yet. You will be asked once",
            _ => "Does the programming, in a terminal",
        });
        self.developer.root().set_visible(!choices.is_empty());
        self.developer.set_choices(&choices);
        self.developer.choose(chosen.as_deref());
    }

    fn develop_with(self: &Rc<Self>, which: &str) {
        let Some((id, whose)) = which.split_once(' ') else {
            return;
        };
        let (agents, id, own) = (self.agents.clone(), id.to_owned(), whose == OWN);
        let (this, toasts) = (Rc::downgrade(self), self.toasts.clone());
        glib::spawn_future_local(async move {
            if !tried(toasts, move || agents.set_developer(&id, own)).await
                && let Some(this) = this.upgrade()
            {
                let listed = this.listed.borrow().clone();
                this.show_developers(&listed.agents);
            }
        });
    }

    fn answer_with(self: &Rc<Self>, id: &str) {
        let (agents, id) = (self.agents.clone(), id.to_owned());
        let this = Rc::downgrade(self);
        let toasts = self.toasts.clone();
        glib::spawn_future_local(async move {
            if !tried(toasts, move || agents.use_for_chats(&id)).await
                && let Some(this) = this.upgrade()
            {
                let before = this.listed.borrow().default.clone();
                this.default.choose(Some(&before));
            }
        });
    }

    /// Asks an agent again once the person comes back to the window from signing in.
    fn watch_window(self: &Rc<Self>) {
        let Some(window) = crate::pieces::window_of(self.place.root()) else {
            return;
        };
        if self.watched.replace(true) {
            return;
        }
        let this = Rc::downgrade(self);
        window.connect_is_active_notify(move |window| {
            if let Some(this) = this.upgrade()
                && window.is_active()
            {
                for row in this.rows.borrow().iter() {
                    row.came_back();
                }
            }
        });
    }
}

const OWN: &str = "own";

/// A choice's ID: `claude-code own`, or `claude-code copy`.
fn which(agent: &str, own: bool) -> String {
    format!("{agent} {}", if own { OWN } else { "copy" })
}

/// All that can program for the person, and whose each is.
fn developers(agents: &[AgentOption]) -> Vec<(String, String)> {
    let mut choices = Vec::new();
    for agent in agents {
        let (name, terminal) = (&agent.name, &agent.terminal);
        if let Some(version) = &terminal.own {
            let words = format!("{name} ({})", whose(true, version.as_deref()));
            choices.push((which(&agent.id, true), words));
        }
        if terminal.copy {
            let words = format!("{name} ({})", whose(false, agent.version.as_deref()));
            choices.push((which(&agent.id, false), words));
        }
    }
    choices
}

/// Whose an agent's program is: `your own, 2.1.358`.
fn whose(own: bool, version: Option<&str>) -> String {
    let whose = if own { "your own" } else { "skyarch's copy" };
    match version {
        Some(version) => format!("{whose}, {version}"),
        None => whose.into(),
    }
}

/// Says what came of something.
fn say(toasts: &Toasts, words: &str) {
    toasts.show(words, Tone::Plain);
}

#[cfg(test)]
mod tests {
    use skyarch_system::agents::InTerminal;

    use super::*;

    #[test]
    fn what_can_program_says_whose_it_is() {
        let agent = |id: &str, own: Option<Option<&str>>, copy: bool| AgentOption {
            id: id.into(),
            name: id.to_uppercase(),
            version: copy.then(|| "1.0".into()),
            terminal: InTerminal {
                own: own.map(|version| version.map(str::to_owned)),
                shared: true,
                copy,
                develops: None,
                desktop: false,
            },
            ..AgentOption::default()
        };
        let agents = [
            agent("skyarch", None, false),
            agent("a", Some(Some("2.1")), true),
            agent("b", Some(None), false),
        ];
        let all = developers(&agents);
        let all: Vec<_> = all
            .iter()
            .map(|(id, words)| (id.as_str(), words.as_str()))
            .collect();
        assert_eq!(
            all,
            [
                ("a own", "A (your own, 2.1)"),
                ("a copy", "A (skyarch's copy, 1.0)"),
                ("b own", "B (your own)")
            ]
        );
    }
}
