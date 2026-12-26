//! The agent's progress while it works: a small sheet in the bottom-right corner with the request,
//! who carries it out (the agent's logo, its name, its model's and the effort) and its latest steps, as
//! they come. It never takes the keyboard and clicks pass through it (an empty input region; the daemon's
//! hit test knows it by its namespace, `skyarch_hypr::PASS_THROUGH`), so the agent works around it.
//! It is there only on the workspace of the request's chat. Of several that run there it shows the one taken
//! up last (`running`), and when that ends, the next. It hides when the last ends: at once when the card opens with the answer, a moment later
//! otherwise.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Label, Orientation, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use super::chat::{Exchange, State, Step};
use super::standing::{Line, Standing, in_words};
use super::view::{agent_icon, short_model, step_row, todo_box};
use crate::cover::{self, Going, Look};
use crate::watch::{Agent, AgentModel, Answering, SKYARCH};
use skyarch_settings::effort::after_model;
use skyarch_settings::logo::agent_icon_name;

/// The most steps shown, the latest.
const SHOWN_STEPS: usize = 4;
/// And beside the agent's own list, of which so many entries are shown.
const STEPS_BESIDE_LIST: usize = 2;
const SHOWN_ENTRIES: usize = 4;
/// Its width, in layout pixels.
const WIDTH: i32 = 360;
/// How long it stays once the request is done.
const DONE_FOR: Duration = Duration::from_secs(3);

pub struct Progress {
    window: ApplicationWindow,
    logo: gtk::Image,
    request: Label,
    /// The agent and its model.
    by: Label,
    /// The effort after them, which stays whole when they are cut short.
    effort: Label,
    steps: gtk::Box,
    /// How it stands, and the line that says so.
    standing: gtk::Box,
    line: RefCell<Option<(Standing, Line)>>,
    /// The timer that hides it, while one runs.
    hiding: Rc<RefCell<Option<glib::SourceId>>>,
    /// It lay over an approval, and stays away until none waits.
    aside: Cell<bool>,
    going: Going,
}

impl Progress {
    /// The sheet, hidden.
    pub fn new(app: &Application) -> Progress {
        let window = ApplicationWindow::new(app);
        window.add_css_class("conversation-host");
        window.add_css_class("progress");
        window.set_title(Some("skyarch progress"));
        window.init_layer_shell();
        window.set_namespace(Some(skyarch_hypr::PASS_THROUGH));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_anchor(Edge::Bottom, true);
        window.set_anchor(Edge::Right, true);
        window.set_margin(Edge::Bottom, 16);
        window.set_margin(Edge::Right, 16);
        // As small as its content, not the size it once had.
        window.set_default_size(WIDTH, 1);
        window.set_can_target(false);
        window.connect_map(pass_through);

        let root = gtk::Box::new(Orientation::Vertical, 8);
        root.add_css_class("conversation");
        root.set_size_request(WIDTH, -1);
        let header = gtk::Box::new(Orientation::Horizontal, 8);
        let logo = agent_icon();
        logo.set_valign(Align::Center);
        header.append(&logo);
        let words = gtk::Box::new(Orientation::Vertical, 1);
        words.set_hexpand(true);
        let line = |class| {
            let line = Label::new(None);
            line.add_css_class(class);
            line.set_ellipsize(gtk::pango::EllipsizeMode::End);
            line.set_xalign(0.0);
            line
        };
        let request = line("request");
        words.append(&request);
        let by = line("by");
        let effort = Label::new(None);
        effort.add_css_class("by");
        let who = gtk::Box::new(Orientation::Horizontal, 0);
        who.append(&by);
        who.append(&effort);
        words.append(&who);
        header.append(&words);
        root.append(&header);
        let steps = gtk::Box::new(Orientation::Vertical, 4);
        root.append(&steps);
        let standing = gtk::Box::new(Orientation::Vertical, 0);
        root.append(&standing);
        window.set_child(Some(&root));

        Progress {
            window,
            logo,
            request,
            by,
            effort,
            steps,
            standing,
            line: RefCell::default(),
            hiding: Rc::default(),
            aside: Cell::default(),
            going: Going::default(),
        }
    }

    /// Who is told that the sheet goes, by itself or not.
    pub fn going(&self) -> &Going {
        &self.going
    }

    /// Shows how `exchange` goes; once it's over, hides a moment later. `agent` has the agents'
    /// names and those of their models.
    pub fn show(&self, exchange: &Exchange, agent: &Agent) {
        if let Some(source) = self.hiding.borrow_mut().take() {
            source.remove();
        }
        let by = By::new(&exchange.answering, agent);
        self.logo.set_icon_name(Some(&by.logo));
        self.logo
            .update_property(&[gtk::accessible::Property::Label(&by.agent)]);
        self.by.set_text(&by.line());
        let effort = by.effort.as_deref().map(after_model);
        self.effort.set_text(&effort.unwrap_or_default());
        // A request may have several lines; this has one.
        self.request.set_text(&exchange.about().replace('\n', " "));
        while let Some(child) = self.steps.first_child() {
            self.steps.remove(&child);
        }
        // What ended it is in the line under them.
        let steps = exchange.steps.len() - usize::from(exchange.end().is_some());
        let todo: Vec<Step> = exchange.todo.iter().map(Step::brief).collect();
        let shown = match todo.is_empty() {
            true => SHOWN_STEPS,
            false => STEPS_BESIDE_LIST,
        };
        for step in &exchange.steps[steps.saturating_sub(shown)..steps] {
            self.steps.append(&step_row(&step.brief()));
        }
        if !todo.is_empty() {
            self.steps.append(&todo_box(&todo, entries_shown(&todo)));
        }
        self.steps.set_visible(steps > 0 || !todo.is_empty());
        self.show_standing(exchange);
        if !self.aside.get() {
            self.window.present();
            pass_through(&self.window);
        }
        if matches!(
            exchange.state,
            State::Done | State::Failed | State::Declined
        ) {
            let window = self.window.downgrade();
            let (hiding, going) = (self.hiding.clone(), self.going.clone());
            let source = glib::timeout_add_local_once(DONE_FOR, move || {
                // Gone once it has run: never removed again.
                hiding.borrow_mut().take();
                if let Some(window) = window.upgrade() {
                    going.hide(&window);
                }
            });
            *self.hiding.borrow_mut() = Some(source);
        }
    }

    /// The line is made anew only when it stands otherwise: what turns goes on turning.
    fn show_standing(&self, exchange: &Exchange) {
        let standing = Standing::of(exchange);
        let mut line = self.line.borrow_mut();
        match line.as_ref() {
            Some((now, line)) if *now == standing => line.words.set_text(&in_words(exchange)),
            _ => {
                let new = Line::new(exchange);
                if let Some((_, old)) = line.take() {
                    self.standing.remove(&old.root);
                }
                self.standing.append(&new.root);
                *line = Some((standing, new));
            }
        }
    }

    /// Goes away if it lies over some of an approval, as it can on a small screen, and says whether it
    /// did. It stays away until [`Progress::comes_back`]: the next step would put it there again.
    pub fn uncover(&self, look: Option<&Look>) -> bool {
        let Some(drawn) = self.window.child() else {
            return false;
        };
        cover::uncover(look, &self.window, &drawn, || {
            self.aside.set(true);
            self.going.hide(&self.window);
        })
    }

    /// No approval waits any more: it shows again with the next step.
    pub fn comes_back(&self) {
        self.aside.set(false);
    }

    #[cfg(test)]
    pub fn window(&self) -> &ApplicationWindow {
        &self.window
    }

    pub fn hide(&self) {
        if let Some(source) = self.hiding.borrow_mut().take() {
            source.remove();
        }
        self.going.hide(&self.window);
    }
}

/// Which entries of the agent's list are shown: the one it is at, with the last that is done before it and
/// what comes after.
fn entries_shown(todo: &[Step]) -> Range<usize> {
    let at = todo.iter().position(|entry| entry.class != "done");
    let at = at.unwrap_or(todo.len()).saturating_sub(1);
    let from = at.min(todo.len().saturating_sub(SHOWN_ENTRIES));
    from..todo.len().min(from + SHOWN_ENTRIES)
}

/// Lets clicks through to what is below: an empty input region.
pub fn pass_through(window: &ApplicationWindow) {
    if let Some(surface) = window.surface() {
        surface.set_input_region(Some(&gtk::cairo::Region::create()));
    }
}

/// Who carries out a request, as people read it.
#[derive(Debug, PartialEq, Eq)]
struct By {
    logo: String,
    agent: String,
    /// The model's name, where one is known.
    model: Option<String>,
    /// The effort it is asked with, where that is known too and isn't the model's own.
    effort: Option<String>,
}

impl By {
    /// `answering` by the names in `agent`'s lists, which are the picker's.
    fn new(answering: &Answering, agent: &Agent) -> By {
        let Answering { model, runs_on, .. } = answering;
        let effort = answering.effort.clone();
        if answering.agent == SKYARCH {
            let model = runs_on.as_ref().or(model.as_ref());
            let model = model.map(|m| short_model(m)).filter(|m| !m.is_empty());
            return By {
                logo: agent_icon_name(SKYARCH),
                agent: SKYARCH.to_owned(),
                effort: effort.filter(|_| model.is_some()),
                model,
            };
        }
        let Some(listed) = agent.agents.iter().find(|a| a.id == answering.agent) else {
            // Turned off meanwhile, or not told of yet.
            return By {
                logo: "lucide-bot-symbolic".to_owned(),
                agent: "Another agent".to_owned(),
                model: None,
                effort: None,
            };
        };
        // What it says it runs on, before what was chosen: it may have had to take another.
        let named = |id: &String| listed.models.iter().find(|m| m.id == *id);
        let runs = runs_on
            .as_ref()
            .and_then(|id| named(id).or_else(|| listed.models.iter().find(|m| is_called(m, id))));
        // Claude Code lists its default as a model, by a name that says no more.
        let chosen = model.as_ref().filter(|id| *id != "default").and_then(named);
        // The effort was chosen for the one that was chosen.
        let another = matches!((runs, chosen), (Some(runs), Some(chosen)) if runs.id != chosen.id);
        let model = runs.or(chosen).map(|m| m.name.clone());
        let model = model.filter(|name| !name.is_empty());
        By {
            logo: agent_icon_name(&listed.id),
            agent: listed.name.clone(),
            effort: effort.filter(|_| model.is_some() && !another),
            model,
        }
    }

    fn line(&self) -> String {
        match &self.model {
            Some(model) => format!("{} · {model}", self.agent),
            None => self.agent.clone(),
        }
    }
}

/// The names of an agent and of the model that it answers with, where that is known, as people read them.
pub fn by_name(answering: &Answering, agent: &Agent) -> (String, Option<String>) {
    let by = By::new(answering, agent);
    (by.agent, by.model)
}

/// Whether `id`, an agent's own word for the model it runs on, is `model`'s name spelt out:
/// `claude-opus-5-5`, or with its date `claude-opus-5-5-20260101`, is `Opus 5.5`, and not `Opus 5`.
fn is_called(model: &AgentModel, id: &str) -> bool {
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let (name, mut id) = (words(&model.name), words(id));
    // A date.
    id.pop_if(|last| last.len() == 8 && last.bytes().all(|b| b.is_ascii_digit()));
    !name.is_empty() && id.ends_with(&name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::AgentOption;

    #[test]
    fn the_list_is_shown_where_the_agent_is_in_it() {
        let shown = |done: usize, of: usize| {
            let entry = |at: usize| Step {
                mark: "",
                class: if at < done { "done" } else { "muted" },
                text: String::new(),
            };
            entries_shown(&(0..of).map(entry).collect::<Vec<_>>())
        };
        assert_eq!(shown(0, 3), 0..3);
        assert_eq!(shown(0, 9), 0..4);
        assert_eq!(shown(3, 9), 2..6);
        assert_eq!(shown(8, 9), 5..9);
        assert_eq!(shown(9, 9), 5..9);
        assert_eq!(shown(1, 1), 0..1);
    }

    fn by(agent: &str, model: Option<&str>, runs_on: Option<&str>) -> By {
        let option = |id: &str, name: &str, models: &[(&str, &str)]| AgentOption {
            id: id.into(),
            name: name.into(),
            models: models
                .iter()
                .map(|(id, name)| AgentModel {
                    id: (*id).into(),
                    name: (*name).into(),
                    ..AgentModel::default()
                })
                .collect(),
            ..AgentOption::default()
        };
        let agents = Agent {
            agents: vec![
                option("skyarch", "skyarch", &[]),
                option(
                    "claude-code",
                    "Claude Code",
                    &[
                        ("default", "Default (recommended)"),
                        ("claude-opus-5", "Opus 5"),
                        ("opus", "Opus 5.6"),
                        ("claude-haiku-4-5-20251001", "Haiku 4.5"),
                    ],
                ),
                option("codex", "Codex", &[("gpt-6-luna", "gpt-6-luna")]),
                option("pi", "Pi", &[("xai/grok-5", "Grok 5 · xAI")]),
            ],
            // What is chosen now, which isn't what the request runs on.
            model: "another".into(),
            active_model: "local/another".into(),
            ..Agent::default()
        };
        let answering = Answering {
            agent: agent.into(),
            model: model.map(str::to_owned),
            effort: Some("high".into()),
            runs_on: runs_on.map(str::to_owned),
        };
        By::new(&answering, &agents)
    }

    fn line(agent: &str, model: Option<&str>, runs_on: Option<&str>) -> String {
        by(agent, model, runs_on).line()
    }

    #[test]
    fn skyarchs_own_agent_has_its_mark_and_its_models_short_name() {
        assert_eq!(by("skyarch", None, None).logo, "skyarch");
        let full = "local/Qwen4-35B-A3B-Q4_K_M";
        assert_eq!(line("skyarch", Some(full), None), "skyarch · Qwen4-35B-A3B");
        assert_eq!(line("skyarch", None, Some(full)), "skyarch · Qwen4-35B-A3B");
        // No model was needed, or none is open yet.
        assert_eq!(line("skyarch", None, None), "skyarch");
    }

    #[test]
    fn a_harness_has_its_logo_and_the_name_of_the_model_chosen() {
        let chosen = by("claude-code", Some("opus"), None);
        assert_eq!(chosen.logo, "agent-claude-code");
        assert_eq!(chosen.agent, "Claude Code");
        assert_eq!(chosen.line(), "Claude Code · Opus 5.6");
        let runs = Some("claude-opus-5-6");
        assert_eq!(line("claude-code", Some("opus"), runs), chosen.line());
        assert_eq!(
            line("codex", Some("gpt-6-luna"), None),
            "Codex · gpt-6-luna"
        );
        // It had to take another.
        let haiku = Some("claude-haiku-4-5-20251001");
        assert_eq!(
            line("claude-code", Some("opus"), haiku),
            "Claude Code · Haiku 4.5"
        );
    }

    #[test]
    fn the_effort_is_said_with_the_model_it_was_chosen_for() {
        let effort = |agent, model, runs_on| by(agent, model, runs_on).effort;
        let high = Some("high".to_owned());
        assert_eq!(effort("codex", Some("gpt-6-luna"), None), high);
        let opus = Some("claude-opus-5-6");
        assert_eq!(effort("claude-code", Some("opus"), opus), high);
        assert_eq!(effort("claude-code", None, opus), high);
        assert_eq!(effort("skyarch", Some("local/qwen"), None), high);
        // It runs on another, or on one that isn't known yet.
        let haiku = Some("claude-haiku-4-5-20251001");
        assert_eq!(effort("claude-code", Some("opus"), haiku), None);
        assert_eq!(effort("claude-code", None, None), None);
        assert_eq!(effort("skyarch", None, None), None);
    }

    #[test]
    fn a_harness_on_its_default_says_what_it_runs_on_once_it_tells() {
        for default in [None, Some("default")] {
            assert_eq!(line("claude-code", default, None), "Claude Code");
            let runs = |id| line("claude-code", default, Some(id));
            assert_eq!(runs("claude-opus-5-6"), "Claude Code · Opus 5.6");
            assert_eq!(runs("claude-opus-5-6-20261201"), "Claude Code · Opus 5.6");
            assert_eq!(runs("claude-opus-5"), "Claude Code · Opus 5");
            // Not in its list: its ID is nothing to read.
            assert_eq!(runs("claude-opus-5-7"), "Claude Code");
        }
    }

    #[test]
    fn pi_shows_its_model_and_an_unknown_agent_is_said_to_be_another() {
        // Pi names its models as they are listed, by their provider too (so does OpenCode).
        let pi = by("pi", None, Some("xai/grok-5"));
        assert_eq!((&*pi.logo, &*pi.line()), ("agent-pi", "Pi · Grok 5 · xAI"));
        assert_eq!(line("pi", None, None), "Pi");
        for id in ["", "gone"] {
            let unknown = by(id, Some("some-id"), Some("some-id"));
            assert_eq!(unknown.logo, "lucide-bot-symbolic");
            assert_eq!(unknown.line(), "Another agent");
        }
    }
}
