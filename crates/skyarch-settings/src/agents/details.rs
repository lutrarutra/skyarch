//! What folds out under an agent's row: its effort, its accounts, what it has used, the models it can't
//! use and why, its version, and whose product it is.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{Align, Orientation, glib};
use skyarch_system::agents::{ANTIGRAVITY, AgentOption, Agents, OPENCODE, said};
use skyarch_ui::{self as ui, Field, Row, Size, Toasts, Variant};

use super::row::maker;
use super::{say, whose};
use crate::effort::effort_control;
use crate::pieces::{Switch, away, persons, tried, window_of};
use crate::usage::widget::UsageList;

/// Which only holds for Google's.
const GOOGLE_NOTICE: &str = "Requests, screenshots and window text go to Google's service, where its staff may \
     read them unless telemetry is off in your Antigravity account.";

type Heard = Box<dyn Fn(Option<String>)>;

pub(super) struct Details {
    root: gtk::Box,
    agents: Arc<dyn Agents>,
    toasts: Toasts,
    problem: gtk::Label,
    effort: gtk::Box,
    effort_shown: Rc<RefCell<(Vec<String>, Option<String>)>>,
    effort_heard: Rc<RefCell<Option<Heard>>>,
    /// Which program the person's terminal starts, and whether that may be skyarch's copy.
    terminal: Row,
    share: Switch,
    accounts: gtk::Box,
    accounts_shown: RefCell<Vec<(String, String)>>,
    pub(super) add_account: gtk::Button,
    pub(super) usage: UsageList,
    unfit: gtk::Label,
    providers: gtk::Box,
    provider_list: gtk::Box,
    providers_shown: RefCell<Vec<(String, String, Option<String>)>>,
    version: gtk::Label,
    pub(super) refresh: gtk::Button,
    foot: gtk::Box,
}

impl Details {
    pub(super) fn new(agent: &AgentOption, agents: &Arc<dyn Agents>, toasts: &Toasts) -> Details {
        let name = &agent.name;
        let root = gtk::Box::new(Orientation::Vertical, 12);
        root.add_css_class("agent-details");
        let problem = ui::muted("");
        root.append(&problem);
        let effort = gtk::Box::new(Orientation::Vertical, 0);
        root.append(&effort);
        let share = {
            let (agents, toasts, id) = (agents.clone(), toasts.clone(), agent.id.clone());
            // Where it couldn't be changed, what the daemon says next puts it back.
            Switch::new(move |on| {
                let (asked, id) = (agents.clone(), id.clone());
                let again = agents.clone();
                let done = tried(toasts.clone(), move || asked.share_in_terminal(&id, on));
                glib::spawn_future_local(async move {
                    if !done.await {
                        let _ = away(move || again.refresh()).await;
                    }
                });
            })
        };
        ui::speak(
            share.widget(),
            &format!("Also use {name} yourself in the terminal"),
        );
        let terminal = Row::new("Also use it yourself in the terminal", "").with(share.widget());
        let own_work = ui::list();
        own_work.append(terminal.root());
        own_work.set_visible(agent.is_harness());
        root.append(&own_work);
        let accounts = ui::list();
        root.append(&accounts);
        let add_account = ui::button("Add a provider", Variant::Outline);
        ui::dress(&add_account, Variant::Outline, Size::Small);
        add_account.set_halign(Align::Start);
        root.append(&add_account);
        let usage = UsageList::new();
        root.append(usage.root());
        let unfit = ui::detail("");
        root.append(&unfit);

        let providers = gtk::Box::new(Orientation::Vertical, 8);
        providers.append(&ui::heading("Servers only for Codex"));
        providers.append(&ui::muted(
            "For a server of your own that offers OpenAI's newer API, called Responses. What is under API \
             models works with more agents. In chats that use such a server, Codex gets its key itself.",
        ));
        let provider_list = ui::list();
        providers.append(&provider_list);
        let add_provider = ui::button("Add a server", Variant::Outline);
        ui::dress(&add_provider, Variant::Outline, Size::Small);
        add_provider.set_halign(Align::Start);
        providers.append(&add_provider);
        root.append(&providers);
        let (asked, told) = (agents.clone(), toasts.clone());
        let of = name.clone();
        add_provider.connect_clicked(move |button| {
            if let Some(parent) = window_of(button) {
                add_server(&parent, &of, &asked, &told);
            }
        });

        let version = ui::muted("");
        version.set_hexpand(true);
        let refresh = ui::button("Refresh", Variant::Outline);
        ui::dress(&refresh, Variant::Outline, Size::Small);
        ui::speak(&refresh, &format!("Refresh {name}"));
        refresh.set_tooltip_text(Some("Ask it again for its account, limits and models"));
        let remove = ui::button("Remove", Variant::Outline);
        ui::dress(&remove, Variant::Outline, Size::Small);
        ui::speak(&remove, &format!("Remove {name}"));
        let (asked, told, of) = (agents.clone(), toasts.clone(), agent.clone());
        remove.connect_clicked(move |button| {
            if let Some(parent) = window_of(button) {
                ask_remove(&parent, &of, &asked, &told);
            }
        });
        let both = gtk::Box::new(Orientation::Horizontal, 8);
        both.append(&refresh);
        both.append(&remove);
        let foot = ui::fold(&version, &both);
        root.append(&foot);
        if agent.is_harness() {
            root.append(&ui::detail(&notice(agent)));
        }
        Details {
            root,
            agents: agents.clone(),
            toasts: toasts.clone(),
            problem,
            effort,
            effort_shown: Rc::default(),
            effort_heard: Rc::default(),
            terminal,
            share,
            accounts,
            accounts_shown: RefCell::default(),
            add_account,
            usage,
            unfit,
            providers,
            provider_list,
            providers_shown: RefCell::default(),
            version,
            refresh,
            foot,
        }
    }

    pub(super) fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Hears each effort the person picks; none: auto.
    pub(super) fn connect_effort(&self, heard: impl Fn(Option<String>) + 'static) {
        *self.effort_heard.borrow_mut() = Some(Box::new(heard));
    }

    /// Shows `agent`, whose model takes the efforts `levels` and has `effort`.
    pub(super) fn show(&self, agent: &AgentOption, levels: &[String], effort: Option<&str>) {
        let on = agent.installed && !agent.off;
        let problem = match (&agent.error, agent.off) {
            (Some(error), true) => said(error),
            (Some(error), false) => {
                format!("{} couldn't be asked what it offers: {error}", agent.name)
            }
            (None, _) => agent.note.clone().unwrap_or_default(),
        };
        self.problem.set_text(&problem);
        self.problem.set_visible(!problem.is_empty());

        self.effort
            .set_visible(agent.usable() && !levels.is_empty());
        let wanted = (levels.to_vec(), effort.map(str::to_owned));
        // While the slider is in the person's hand it shows this already.
        if *self.effort_shown.borrow() != wanted {
            ui::clear(&self.effort);
            if !levels.is_empty() {
                let (shown, heard) = (self.effort_shown.clone(), self.effort_heard.clone());
                self.effort
                    .append(&effort_control(levels, effort, move |effort| {
                        shown.borrow_mut().1.clone_from(&effort);
                        if let Some(heard) = heard.borrow().as_ref() {
                            heard(effort);
                        }
                    }));
            }
            self.effort_shown.replace(wanted);
        }

        self.terminal.set_detail(&in_terminal(agent));
        self.share.show(agent.terminal.shared);
        self.share.widget().set_sensitive(agent.installed);

        self.show_accounts(agent, on);
        // Its row has the button to sign in while it can't answer without.
        let sign_in = match agent.signed_in {
            Some(true) => agent.many_providers().then_some("Add a provider"),
            _ => (agent.is_harness() && agent.usable()).then_some("Sign in"),
        };
        self.add_account.set_visible(on && sign_in.is_some());
        let sign_in = sign_in.unwrap_or_default();
        self.add_account.set_label(sign_in);
        ui::speak(&self.add_account, &format!("{}: {sign_in}", agent.name));
        self.usage.root().set_opacity(if on { 1.0 } else { 0.6 });

        let unfit: Vec<_> = agent
            .unfit
            .iter()
            .map(|(name, why)| format!("{name}: {why}"))
            .collect();
        self.unfit.set_text(&unfit.join("\n"));
        self.unfit.set_visible(on && !unfit.is_empty());

        self.providers.set_visible(on && agent.adds_models);
        if agent.adds_models && *self.providers_shown.borrow() != agent.providers {
            ui::clear(&self.provider_list);
            for (id, name, url) in &agent.providers {
                let about = match url.as_deref() {
                    Some(url) if is_skyarchs(url) => {
                        "Doesn't answer any more: choose the model on this computer above instead"
                    }
                    url => url.unwrap_or(id),
                };
                self.provider_list.append(Row::new(name, about).root());
            }
            self.providers_shown.replace(agent.providers.clone());
        }
        self.provider_list.set_visible(!agent.providers.is_empty());

        self.version.set_text(&match &agent.version {
            Some(version) => format!("Version {version}"),
            None => String::new(),
        });
        self.foot.set_visible(on && agent.is_harness());
    }

    /// What it is signed in to, one row each.
    fn show_accounts(&self, agent: &AgentOption, on: bool) {
        self.accounts.set_visible(on && !agent.accounts.is_empty());
        if *self.accounts_shown.borrow() == agent.accounts {
            return;
        }
        ui::clear(&self.accounts);
        for (id, name) in &agent.accounts {
            let sign_out = ui::button("Sign out", Variant::Outline);
            ui::dress(&sign_out, Variant::Outline, Size::Small);
            ui::speak(&sign_out, &format!("Sign {} out of {name}", agent.name));
            sign_out.set_tooltip_text(Some(&format!(
                "{} forgets this account or key, and its open chats begin anew. A copy you installed \
                 yourself stays signed in.",
                agent.name
            )));
            self.accounts
                .append(Row::new(name, "").with(&sign_out).root());
            let (agents, toasts) = (self.agents.clone(), self.toasts.clone());
            let (of, id) = (agent.id.clone(), id.clone());
            let words = format!("{} is signed out of {name}.", agent.name);
            sign_out.connect_clicked(move |button| {
                let (agents, toasts) = (agents.clone(), toasts.clone());
                let (of, id, words) = (of.clone(), id.clone(), words.clone());
                let button = button.clone();
                ui::set_busy(&button, true);
                glib::spawn_future_local(async move {
                    // Its row goes once the agents have been asked again.
                    match tried(toasts.clone(), move || agents.sign_out(&of, &id)).await {
                        true => say(&toasts, &words),
                        false => ui::set_busy(&button, false),
                    }
                });
            });
        }
        self.accounts_shown.replace(agent.accounts.clone());
    }
}

/// What the person's terminal starts by the agent's name.
fn in_terminal(agent: &AgentOption) -> String {
    let (terminal, command) = (&agent.terminal, command(&agent.id));
    match &terminal.own {
        Some(version) => {
            let whose = whose(true, version.as_deref());
            format!("In the terminal, {command} is {whose}")
        }
        None if terminal.shared && terminal.copy => format!(
            "In the terminal, {command} is skyarch's copy, with a sign-in and chats of your own. One you install \
             yourself goes first"
        ),
        None => format!("In the terminal there is no {command}"),
    }
}

/// The name its program is started by.
fn command(agent: &str) -> &'static str {
    match agent {
        skyarch_system::agents::CLAUDE_CODE => "claude",
        skyarch_system::agents::CODEX => "codex",
        skyarch_system::agents::PI => "pi",
        OPENCODE => "opencode",
        _ => "agy",
    }
}

/// What removing `agent` does, before it is done.
fn removes(agent: &AgentOption) -> String {
    let mut words =
        "Its program is deleted, which frees its space, and what it does now ends.".to_owned();
    if agent.terminal.shared && agent.terminal.copy && agent.terminal.own.is_none() {
        words += &format!(
            " In your terminal {} goes too; your chats and settings there stay.",
            command(&agent.id)
        );
    }
    if agent.terminal.own.is_some() {
        words += " The one you installed yourself stays.";
    }
    words + " You can install it here again."
}

/// Whether the address is that of skyarch's own model server, which takes only skyarch's key.
fn is_skyarchs(url: &str) -> bool {
    ["://127.0.0.1:8181", "://localhost:8181"]
        .iter()
        .any(|at| url.contains(at))
}

/// Asks before skyarch's copy of an agent is deleted, and whether its sign-in goes with it.
fn ask_remove(
    parent: &gtk::Window,
    agent: &AgentOption,
    agents: &Arc<dyn Agents>,
    toasts: &Toasts,
) {
    let name = agent.name.clone();
    let dialog = persons(ui::Dialog::new(
        parent,
        &format!("Remove {name}?"),
        &removes(agent),
    ));
    let everything = ui::checkbox("Also sign out, and delete its settings");
    dialog.body().append(&everything);
    dialog.add_cancel("Cancel");
    let remove = dialog.add_action("Remove", Variant::Destructive);
    let (agents, toasts, shown) = (agents.clone(), toasts.clone(), dialog.clone());
    let id = agent.id.clone();
    remove.connect_clicked(move |remove| {
        ui::set_busy(remove, true);
        let (agents, toasts, shown) = (agents.clone(), toasts.clone(), shown.clone());
        let (id, everything) = (id.clone(), everything.is_active());
        let words = format!("{name} is removed.");
        glib::spawn_future_local(async move {
            let done = tried(toasts.clone(), move || agents.uninstall(&id, everything)).await;
            shown.close();
            if done {
                say(&toasts, &words);
            }
        });
    });
    dialog.present();
}

/// Gives Codex a server that skyarch has no part in: its address and, by name, where its key is.
fn add_server(parent: &gtk::Window, agent: &str, agents: &Arc<dyn Agents>, toasts: &Toasts) {
    let dialog = persons(ui::Dialog::new(
        parent,
        "Add a server",
        &format!("{agent} asks it directly. It has to offer OpenAI's newer API, called Responses."),
    ));
    let name = ui::input("office");
    let url = ui::input("http://192.168.1.20:8080/v1");
    let variable = ui::input("OFFICE_API_KEY");
    let named = Field::new("Name", &name);
    let at = Field::new("Address", &url);
    let key = Field::new("Variable with its key, if it takes one", &variable).with_help(
        "The name of an environment variable. Don't type the key itself: skyarch doesn't keep this one.",
    );
    for field in [&named, &at, &key] {
        dialog.body().append(field.root());
    }
    dialog.add_cancel("Cancel");
    let add = dialog.add_action("Add", Variant::Solid);
    let (agents, toasts, shown) = (agents.clone(), toasts.clone(), dialog.clone());
    add.connect_clicked(move |add| {
        let words = |entry: &gtk::Entry| entry.text().trim().to_owned();
        let (called, address, holds) = (words(&name), words(&url), words(&variable));
        let wrong = problem(&called, &address, &holds);
        let of = |at: Wrong| {
            wrong
                .filter(|(which, _)| *which == at)
                .map(|(_, words)| words)
        };
        named.set_error(of(Wrong::Name));
        at.set_error(of(Wrong::Address));
        key.set_error(of(Wrong::Variable));
        if wrong.is_some() {
            return;
        }
        ui::set_busy(add, true);
        let (agents, toasts) = (agents.clone(), toasts.clone());
        let (shown, add, at) = (shown.clone(), add.clone(), at.clone());
        glib::spawn_future_local(async move {
            let words = format!("Added {called}. Its models show once it answers.");
            let added = away(move || agents.add_provider(&called, &address, &holds)).await;
            ui::set_busy(&add, false);
            match added {
                Some(Ok(())) => {
                    shown.close();
                    say(&toasts, &words);
                }
                Some(Err(error)) => at.set_error(Some(&error.to_string())),
                None => {}
            }
        });
    });
    dialog.present();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wrong {
    Name,
    Address,
    Variable,
}

/// What is wrong with a server to add.
fn problem(name: &str, url: &str, variable: &str) -> Option<(Wrong, &'static str)> {
    if name.is_empty() {
        return Some((Wrong::Name, "Give it a name."));
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        let words = "The address starts with http:// or https://.";
        return Some((Wrong::Address, words));
    }
    // A key typed here by mistake would land in Codex's settings.
    let named = variable
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !variable.starts_with(|c: char| c.is_ascii_digit());
    let words = "Give the variable's name, such as OFFICE_API_KEY, not the key itself.";
    (!named).then_some((Wrong::Variable, words))
}

/// The small print: whose it is.
fn notice(agent: &AgentOption) -> String {
    let (name, maker) = (&agent.name, maker(&agent.id));
    let whose = format!(
        "{name} is a product of {maker}. skyarch is an independent project, not affiliated with them. What \
         the system agent uses here is apart from what you use in the terminal: each has its own account and \
         settings. You sign in with {name} itself, and skyarch never sees the credentials."
    );
    match agent.id == ANTIGRAVITY {
        true => format!("{GOOGLE_NOTICE}\n{whose}"),
        false => whose,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_typed_as_the_variable_isnt_taken() {
        let wrong = |name, url, variable| problem(name, url, variable).map(|(at, _)| at);
        assert_eq!(wrong("office", "http://x/v1", ""), None);
        assert_eq!(wrong("office", "https://x/v1", "OFFICE_KEY"), None);
        assert_eq!(wrong("", "http://x", ""), Some(Wrong::Name));
        assert_eq!(wrong("office", "x", ""), Some(Wrong::Address));
        for key in ["sk-abc", "1KEY", "a b"] {
            assert_eq!(wrong("office", "http://x", key), Some(Wrong::Variable));
        }
    }

    #[test]
    fn the_terminals_program_is_named_and_what_goes_with_it() {
        let mut agent = AgentOption {
            id: "claude-code".into(),
            installed: true,
            ..AgentOption::default()
        };
        assert_eq!(in_terminal(&agent), "In the terminal there is no claude");
        assert!(!removes(&agent).contains("claude"));
        agent.terminal.copy = true;
        assert!(!removes(&agent).contains("claude"), "it isn't theirs");
        agent.terminal.shared = true;
        assert!(in_terminal(&agent).contains("claude is skyarch's copy"));
        assert!(removes(&agent).contains("In your terminal claude goes too; your chats"));
        agent.terminal.own = Some(Some("2.1.358".into()));
        assert_eq!(
            in_terminal(&agent),
            "In the terminal, claude is your own, 2.1.358"
        );
        assert!(removes(&agent).contains("installed yourself stays"));
    }

    #[test]
    fn a_server_that_was_skyarchs_own_is_known() {
        assert!(is_skyarchs("http://127.0.0.1:8181/v1"));
        assert!(!is_skyarchs("http://192.168.1.20:8181/v1"));
    }

    #[test]
    fn every_agent_says_whose_it_is() {
        let agent = |id: &str| AgentOption {
            id: id.into(),
            name: id.into(),
            ..AgentOption::default()
        };
        assert!(notice(&agent("codex")).contains("a product of OpenAI"));
        assert!(notice(&agent(ANTIGRAVITY)).contains("Google's service"));
    }
}
