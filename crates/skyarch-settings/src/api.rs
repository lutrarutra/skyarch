//! The services whose models the agents may use: added once here, with the person's key, for every agent
//! that works with them (docs/reports/shared-models.md).
//!
//! The key goes from its field to the keyring, through the daemon; nothing shows it again.

mod add;
mod choose;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{Align, Orientation, glib};
use skyarch_system::agents::{
    About, Agents, Daemon, LOCAL, Needs, Offered, Price, Service, ServiceModel, Told,
};
use skyarch_system::{Error, Secret};
use skyarch_ui::{self as ui, Field, Row, Size, Toasts, Tone, Variant};

use crate::pieces::{
    Following, Place, Rows, Switch, away, follow, keep, persons, tried, window_of,
};
use crate::positions;

const ICON: &str = "lucide-key-round-symbolic";

/// The page. Keep it for as long as it's shown.
pub struct ApiPage {
    place: Place,
    agents: Arc<dyn Agents>,
    toasts: Toasts,
    /// That there is none.
    keyring: gtk::Box,
    empty: gtk::Box,
    heading: gtk::Label,
    rows: Rows<Shown>,
    services: RefCell<Vec<Service>>,
    /// Models that were turned off here: they stay in their place, to be turned on again.
    off: RefCell<Vec<(String, ServiceModel)>>,
    following: RefCell<Vec<Following>>,
}

/// What a row shows.
#[derive(Debug, Clone, PartialEq)]
enum Shown {
    /// And whether it is without a model that is on.
    Service(Service, bool),
    /// Of a service, and whether the agents may use it.
    Model(String, ServiceModel, bool),
}

impl std::fmt::Debug for ApiPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiPage").finish_non_exhaustive()
    }
}

impl ApiPage {
    pub fn new(toasts: &Toasts) -> Rc<ApiPage> {
        ApiPage::with(Arc::new(Daemon::default()), toasts)
    }

    /// One that shows other services than the daemon's.
    pub fn with(agents: Arc<dyn Agents>, toasts: &Toasts) -> Rc<ApiPage> {
        let page = gtk::Box::new(Orientation::Vertical, 12);
        page.append(&ui::muted(
            "Add a service once. Every agent that works with it can then use its models.",
        ));
        let keyring = ui::notice(
            "No keyring is running on this computer. skyarch keeps your keys there, and the addresses that you \
             confirmed. Until there is one, such as GNOME Keyring, only a service on this computer that takes no \
             key can be added and used.",
            Tone::Warning,
        );
        keyring.set_visible(false);
        page.append(&keyring);
        let empty = ui::nothing(
            ICON,
            "No services yet. With a key from OpenAI, Anthropic, Gemini or OpenRouter, your agents can \
             use its models.",
        );
        page.append(&empty);
        let heading = ui::heading("Your services");
        page.append(&heading);
        let rows = Rows::new();
        page.append(rows.list());
        let add = ui::button_with_icon("lucide-plus-symbolic", "Add a service", Variant::Solid);
        add.set_halign(Align::Start);
        page.append(&add);
        page.append(&ui::notice(
            "What you ask, and pictures of your screen, go to the service whose model answers. You pay the \
             service for them.",
            Tone::Plain,
        ));
        page.append(&ui::notice(
            "Your keys stay in this computer's keyring. The other agents ask through skyarch, which adds the \
             key on the way, so they never see it.",
            Tone::Plain,
        ));
        let this = Rc::new(ApiPage {
            place: Place::new(&page),
            agents,
            toasts: toasts.clone(),
            keyring,
            empty,
            heading,
            rows,
            services: RefCell::default(),
            off: RefCell::default(),
            following: RefCell::default(),
        });
        let asked = Rc::downgrade(&this);
        add.connect_clicked(move |_| {
            if let Some(this) = asked.upgrade() {
                this.add();
            }
        });
        this.place.connect_again(&this, ApiPage::follow);
        refresh_lists(this.place.root(), &this.agents);
        this.follow();
        this
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    fn follow(self: &Rc<Self>) {
        let (this, agents) = (Rc::downgrade(self), self.agents.clone());
        let opened = keep(async move {
            let told = away(move || agents.follow()).await;
            let Some(this) = this.upgrade() else { return };
            match told {
                Some(Ok(told)) => {
                    let news = follow(&this, told, ApiPage::told);
                    this.following.borrow_mut().push(news);
                }
                Some(Err(error)) => this.show_error(&error),
                None => {}
            }
        });
        *self.following.borrow_mut() = vec![opened];
    }

    fn told(self: &Rc<Self>, told: Told) {
        match told {
            Told::Agents(Err(error)) => self.show_error(&error),
            // What the services have changes with these.
            Told::Models(..) => self.read(),
            _ => {}
        }
    }

    /// Reads the services anew.
    fn read(self: &Rc<Self>) {
        let (this, agents) = (Rc::downgrade(self), self.agents.clone());
        glib::spawn_future_local(async move {
            let services = away(move || agents.services()).await;
            let Some(this) = this.upgrade() else { return };
            match services {
                Some(Ok(services)) => {
                    *this.services.borrow_mut() = services;
                    this.show();
                }
                Some(Err(error)) => this.show_error(&error),
                None => {}
            }
        });
    }

    fn show_error(&self, error: &Error) {
        self.place.show_error(ICON, error);
    }

    fn show(self: &Rc<Self>) {
        self.place.show_page();
        let services = self.services.borrow().clone();
        let shown = shown(&services, &self.off.borrow());
        let none = services.iter().any(|s| s.needs == Some(Needs::Keyring));
        self.keyring.set_visible(none);
        self.empty.set_visible(shown.is_empty());
        self.heading.set_visible(!shown.is_empty());
        self.rows.list().set_visible(!shown.is_empty());
        self.rows.show(shown, |one| match one {
            Shown::Service(service, idle) => self.service_row(service, *idle).upcast(),
            Shown::Model(service, model, on) => self.model_row(service, model, *on).upcast(),
        });
    }

    fn service_row(self: &Rc<Self>, service: &Service, idle: bool) -> gtk::Box {
        let name = &service.name;
        let act = |text: &str, spoken: &str, act: fn(&Rc<ApiPage>, &Service)| {
            let button = ui::button(text, Variant::Outline);
            ui::dress(&button, Variant::Outline, Size::Small);
            ui::speak(&button, spoken);
            let (this, service) = (Rc::downgrade(self), service.clone());
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    act(&this, &service);
                }
            });
            button
        };
        let models = act(
            "Models",
            &format!("Choose models of {name}"),
            |this, service| {
                this.choose(&service.id, None);
            },
        );
        let key = match service.has_key {
            true => "New key",
            false => "Add key",
        };
        let key = act(key, &format!("{key} for {name}"), ApiPage::ask_key);
        key.set_visible(service.takes_key && service.needs != Some(Needs::Address));
        let remove = ui::icon_button("lucide-trash-2-symbolic", &format!("Remove {name}"));
        let (this, of) = (Rc::downgrade(self), service.clone());
        remove.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.ask_remove(&of);
            }
        });
        let confirm = act(
            "Confirm",
            &format!("Confirm the address of {name}"),
            ApiPage::ask_confirm,
        );
        confirm.set_visible(service.needs == Some(Needs::Confirm));
        let elsewhere = act(
            "Address",
            &format!("Change the address of {name}"),
            ApiPage::ask_address,
        );
        let unsure = matches!(
            service.needs,
            Some(Needs::Confirm | Needs::NewKey | Needs::Address)
        );
        elsewhere.set_visible(!service.known);
        // It isn't asked for them either.
        models.set_visible(!unsure && service.needs != Some(Needs::Keyring));
        let mut about = match wants(service) {
            Some(wants) => wants.to_owned(),
            None if idle => format!("No model is on. {}", works_with(service)),
            None => works_with(service),
        };
        if !service.known {
            about = format!("{}. {about}", service.url);
        }
        let row = Row::new(name, &about)
            .with_icon("lucide-globe-symbolic")
            .with(&confirm)
            .with(&elsewhere)
            .with(&models)
            .with(&key)
            .with(&remove);
        row.root().clone()
    }

    fn model_row(self: &Rc<Self>, service: &str, model: &ServiceModel, on: bool) -> gtk::Box {
        let this = Rc::downgrade(self);
        let (of, named) = (service.to_owned(), model.clone());
        let switch = Switch::new(move |on| {
            if let Some(this) = this.upgrade() {
                this.turn(&of, &named, on);
            }
        });
        switch.show(on);
        let mut about = facts(model.exact(), &model.about, model.vision);
        if model.gone {
            about = match about.as_str() {
                "" => GONE.into(),
                about => format!("{GONE} · {about}"),
            };
        }
        let mut row = Row::new(model.shown(), &about);
        // One that is off isn't in the daemon's list, which keeps it.
        if on {
            let this = Rc::downgrade(self);
            row = row.with(&positions::button(model, false, &self.agents, move || {
                if let Some(this) = this.upgrade() {
                    this.read();
                }
            }));
        }
        let row = row.with(switch.widget()).root().clone();
        // Under the service's name, not its icon.
        if let Some(line) = row.first_child() {
            line.set_margin_start(30);
        }
        row
    }

    /// Lets the agents use a model, or no longer.
    fn turn(self: &Rc<Self>, service: &str, model: &ServiceModel, on: bool) {
        let (agents, name) = (self.agents.clone(), model.name.clone());
        let one = (service.to_owned(), model.clone());
        if !on && !self.off.borrow().contains(&one) {
            self.off.borrow_mut().push(one);
        }
        let done = tried(self.toasts.clone(), move || match on {
            true => agents.add_model(&name, None),
            false => agents.remove_model(&name),
        });
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let worked = done.await;
            if let Some(this) = this.upgrade() {
                if !worked {
                    // Its switch shows what isn't so.
                    this.rows.doubt();
                }
                this.read();
            }
        });
    }

    /// Has the person choose of the service's models: of those that it just `offered`, or else it is asked.
    fn choose(self: &Rc<Self>, id: &str, offered: Option<Vec<Offered>>) {
        // With the models it has now: a row's service doesn't tell them.
        let services = self.services.borrow();
        let service = services.iter().find(|service| service.id == id).cloned();
        drop(services);
        if let (Some(parent), Some(service)) = (window_of(self.place.root()), service) {
            let this = Rc::downgrade(self);
            choose::models(&parent, &service, &self.agents, offered, move || {
                if let Some(this) = this.upgrade() {
                    this.read();
                }
            });
        }
    }

    /// What comes once a service was added, or has another key or address: its models.
    fn go_on(self: &Rc<Self>) -> impl Fn(&str, Vec<Offered>) + 'static {
        let this = Rc::downgrade(self);
        move |id, offered| {
            let Some(this) = this.upgrade() else { return };
            let id = id.to_owned();
            let agents = this.agents.clone();
            let this = Rc::downgrade(&this);
            glib::spawn_future_local(async move {
                let services = away(move || agents.services()).await;
                let (Some(this), Some(Ok(services))) = (this.upgrade(), services) else {
                    return;
                };
                *this.services.borrow_mut() = services;
                this.show();
                this.choose(&id, Some(offered));
            });
        }
    }

    fn add(self: &Rc<Self>) {
        if let Some(parent) = window_of(self.place.root()) {
            let known = self.services.borrow().clone();
            add::service(&parent, &known, &self.agents, self.go_on());
        }
    }

    fn ask_key(self: &Rc<Self>, service: &Service) {
        self.ask_again(service, add::New::Key);
    }

    fn ask_address(self: &Rc<Self>, service: &Service) {
        self.ask_again(service, add::New::Address);
    }

    fn ask_again(self: &Rc<Self>, service: &Service, what: add::New) {
        if let Some(parent) = window_of(self.place.root()) {
            add::again(&parent, service, what, &self.agents, self.go_on());
        }
    }

    fn ask_confirm(self: &Rc<Self>, service: &Service) {
        let Some(parent) = window_of(self.place.root()) else {
            return;
        };
        let (this, of) = (Rc::downgrade(self), service.clone());
        persons(ui::ask(
            &parent,
            &format!("Is this the address of {}?", service.name),
            &format!(
                "{}\n\nWhat you ask its models is sent there, and pictures of your screen.",
                service.url
            ),
            "Confirm",
            move || {
                let Some(this) = this.upgrade() else { return };
                let agents = this.agents.clone();
                let done = tried(this.toasts.clone(), move || {
                    agents.confirm_service(&of.id, &of.url)
                });
                glib::spawn_future_local(async move {
                    done.await;
                    this.read();
                });
            },
        ));
    }

    fn ask_remove(self: &Rc<Self>, service: &Service) {
        let Some(parent) = window_of(self.place.root()) else {
            return;
        };
        let (this, id) = (Rc::downgrade(self), service.id.clone());
        let about = match service.takes_key {
            true => {
                "Its key is deleted here, and no agent can use its models. To be sure the key is of no \
                 more use to anyone, also delete it on the service's website."
            }
            false => "No agent can use its models any more.",
        };
        persons(ui::confirm(
            &parent,
            &format!("Remove {}?", service.name),
            about,
            "Remove",
            move || {
                let Some(this) = this.upgrade() else { return };
                this.off.borrow_mut().retain(|(of, _)| *of != id);
                let agents = this.agents.clone();
                let done = tried(this.toasts.clone(), move || agents.forget_service(&id));
                glib::spawn_future_local(async move {
                    done.await;
                    this.read();
                });
            },
        ));
    }
}

/// Has the services asked for their lists again whenever `page` comes up; the daemon does so for old ones alone, and
/// what is new changes the page.
pub(crate) fn refresh_lists(page: &gtk::Widget, agents: &Arc<dyn Agents>) {
    let agents = agents.clone();
    page.connect_map(move |_| {
        let agents = agents.clone();
        glib::spawn_future_local(async move {
            // Nobody asked for it, so nobody is told that it didn't work.
            let _ = away(move || agents.refresh_lists()).await;
        });
    });
}

/// Asks for a key or token and has it kept, for the address `url`; `done` once it is. An empty one isn't taken.
pub(crate) fn ask_secret(
    parent: &gtk::Window,
    (title, about): (&str, &str),
    (label, help): (&str, &str),
    (kept_as, url, agents): (&str, &str, &Arc<dyn Agents>),
    done: impl Fn() + 'static,
) -> ui::Dialog {
    let dialog = persons(ui::Dialog::new(parent, title, about));
    let entry = ui::password(label);
    let field = Field::new(label, &entry).with_help(help);
    dialog.body().append(field.root());
    dialog.add_cancel("Cancel");
    let save = dialog.add_action("Save", Variant::Solid);
    let pressed = save.clone();
    entry.connect_activate(move |_| pressed.emit_clicked());
    let done = Rc::new(done);
    let (agents, shown) = (agents.clone(), dialog.clone());
    let kept_as = (kept_as.to_owned(), url.to_owned());
    save.connect_clicked(move |save| {
        let typed = entry.text().trim().to_owned();
        if typed.is_empty() {
            field.set_error(Some("Type or paste it first."));
            return;
        }
        field.set_error(None);
        let secret = Secret::new(typed);
        ui::set_busy(save, true);
        let (agents, kept_as) = (agents.clone(), kept_as.clone());
        let (shown, save, field) = (shown.clone(), save.clone(), field.clone());
        let (entry, done) = (entry.clone(), done.clone());
        glib::spawn_future_local(async move {
            let kept = away(move || agents.set_key(&kept_as.0, &kept_as.1, secret)).await;
            ui::set_busy(&save, false);
            match kept {
                Some(Ok(())) => {
                    entry.set_text("");
                    shown.close();
                    done();
                }
                Some(Err(error)) => field.set_error(Some(&error.to_string())),
                None => {}
            }
        });
    });
    dialog.present();
    dialog
}

/// The rows: each service that was added, and its models under it. `off` were turned off here.
fn shown(services: &[Service], off: &[(String, ServiceModel)]) -> Vec<Shown> {
    let mut rows = Vec::new();
    let added = services.iter().filter(|s| s.id != LOCAL);
    for service in added {
        let on = |model: &ServiceModel| service.models.iter().any(|one| one.name == model.name);
        let off = off
            .iter()
            .filter(|(of, model)| *of == service.id && !on(model));
        let mut models: Vec<(ServiceModel, bool)> = service
            .models
            .iter()
            .map(|one| (one.clone(), true))
            .chain(off.map(|(_, model)| (model.clone(), false)))
            .collect();
        if !service.is_added() && models.is_empty() {
            continue;
        }
        models.sort_by(|(one, _), (other, _)| one.model.cmp(&other.model));
        // What its row shows of the service has nothing to do with its models.
        let alone = Service {
            models: Vec::new(),
            ..service.clone()
        };
        rows.push(Shown::Service(alone, models.iter().all(|(_, on)| !on)));
        let of = |(model, on)| Shown::Model(service.id.clone(), model, on);
        rows.extend(models.into_iter().map(of));
    }
    rows
}

/// What has to be done before a service is asked.
fn wants(service: &Service) -> Option<&'static str> {
    Some(match service.needs? {
        Needs::Key => "Its models can't answer without a key",
        Needs::NewKey => {
            "Its key was given for another address, so it isn't used. Add the key again to use it here"
        }
        Needs::Confirm => "Nothing is sent there until you confirm the address",
        Needs::Address => {
            "Others could read its key on the way, so it isn't sent. Change the address to one with https://, an IP \
             address in your home or a name that ends in .local"
        }
        Needs::Keyring => "Not used without a keyring",
    })
}

/// `Works with skyarch, Codex and Pi`.
pub(crate) fn works_with(service: &Service) -> String {
    let sure = |agent: &&String| !service.unsure.contains(agent);
    let sure: Vec<&str> = service
        .works_with
        .iter()
        .filter(sure)
        .map(String::as_str)
        .collect();
    let mut told = match sure.as_slice() {
        [] => "Works with no agent".to_owned(),
        [one] => format!("Works with {one}"),
        [first @ .., last] => format!("Works with {} and {last}", first.join(", ")),
    };
    if !service.unsure.is_empty() {
        told += &format!(", perhaps with {}", service.unsure.join(" and "));
    }
    told
}

const GONE: &str = "The service no longer has it";

/// What is known of a model that matters to people, after its `exact` name: `No pictures · 200k tokens`. skyarch's own
/// agent needs pictures and tools, so that comes first.
pub(crate) fn facts(exact: Option<&str>, about: &About, pictures: Option<bool>) -> String {
    let mut all: Vec<String> = exact.map(str::to_owned).into_iter().collect();
    let mut say = |fact: Option<String>| all.extend(fact);
    say((pictures == Some(false)).then(|| "No pictures".into()));
    say((about.tools == Some(false)).then(|| "No tools".into()));
    say(about
        .window
        .map(|window| format!("{} tokens", short(window))));
    say(about
        .price
        .map(|Price { input, output }| match (input, output) {
            (0, 0) => "Free".into(),
            _ => format!("{} in, {} out", dollars(input), dollars(output)),
        }));
    say(about.until.as_ref().map(|day| format!("Ends {day}")));
    all.join(" · ")
}

/// `200k`, `1M`.
fn short(tokens: u64) -> String {
    match tokens {
        // 1048576 is a million to people, and 131072 is 128k.
        1_000_000.. => {
            let millions = format!("{:.1}", tokens as f64 / 1e6);
            format!("{}M", millions.trim_end_matches(".0"))
        }
        1024.. if tokens.is_multiple_of(1024) => format!("{}k", tokens / 1024),
        1000.. => format!("{}k", tokens / 1000),
        _ => tokens.to_string(),
    }
}

/// Of millionths of a dollar: `$3`, `$0.15`.
fn dollars(millionths: u64) -> String {
    match millionths as f64 / 1e6 {
        whole if whole.fract() == 0.0 => format!("${whole}"),
        some if some >= 0.01 => format!("${some:.2}"),
        some => format!("${}", format!("{some:.4}").trim_end_matches('0')),
    }
}

#[cfg(test)]
mod tests {
    use skyarch_system::agents::ServiceModel;

    use super::*;

    #[test]
    fn a_service_that_isnt_asked_says_what_to_do() {
        let read = |needs: &str| -> Service {
            serde_json::from_str(&format!(r#"{{"id": "lab", "needs": {needs}}}"#)).unwrap()
        };
        assert_eq!(wants(&read("null")), None);
        for (needs, says) in [
            (r#""no_key""#, "without a key"),
            (r#""new_key""#, "Add the key again"),
            (r#""confirm""#, "confirm the address"),
            (r#""open""#, "https://"),
            (r#""no_address""#, "https://"),
            (r#""no_keyring""#, "keyring"),
        ] {
            assert!(wants(&read(needs)).unwrap().contains(says), "{needs}");
        }
    }

    fn service(id: &str, has_key: bool, models: &[&str]) -> Service {
        Service {
            id: id.into(),
            known: true,
            takes_key: true,
            has_key,
            models: models
                .iter()
                .map(|&model| ServiceModel {
                    name: format!("{id}/{model}"),
                    model: model.into(),
                    ..ServiceModel::default()
                })
                .collect(),
            ..Service::default()
        }
    }

    #[test]
    fn a_model_turned_off_keeps_its_place() {
        let services = [
            service(LOCAL, false, &["qwen"]),
            service("openai", true, &["a", "c"]),
            service("anthropic", false, &[]),
        ];
        let off = [(
            "openai".to_owned(),
            service("openai", true, &["b"]).models.remove(0),
        )];
        let rows = shown(&services, &off);
        let models: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                Shown::Model(_, model, on) => Some((model.model.as_str(), *on)),
                Shown::Service(..) => None,
            })
            .collect();
        assert_eq!(models, [("a", true), ("b", false), ("c", true)]);
        // This computer and one that nothing is kept of aren't there.
        assert_eq!(rows.len(), 4);
        // On again, it's there once.
        let again = [service("openai", true, &["a", "b"])];
        assert_eq!(shown(&again, &off).len(), 3);
    }

    #[test]
    fn who_it_works_with_is_a_sentence() {
        let mut service = Service::default();
        assert_eq!(works_with(&service), "Works with no agent");
        service.works_with = vec!["skyarch".into()];
        assert_eq!(works_with(&service), "Works with skyarch");
        service.works_with.extend(["Pi".into(), "Codex".into()]);
        assert_eq!(works_with(&service), "Works with skyarch, Pi and Codex");
        service.unsure = vec!["Codex".into()];
        assert_eq!(
            works_with(&service),
            "Works with skyarch and Pi, perhaps with Codex"
        );
    }

    #[test]
    fn what_is_known_of_a_model_is_a_few_words() {
        let nothing = About::default();
        assert_eq!(facts(None, &nothing, None), "");
        assert_eq!(facts(Some("m-1"), &nothing, Some(true)), "m-1");
        let about = About {
            window: Some(131_072),
            tools: Some(false),
            price: Some(Price {
                input: 3_000_000,
                output: 150_000,
            }),
            until: Some("2027-06-01".into()),
            ..About::default()
        };
        assert_eq!(
            facts(None, &about, Some(false)),
            "No pictures · No tools · 128k tokens · $3 in, $0.15 out · Ends 2027-06-01"
        );
        let shorts = [8192, 200_000, 1_000_000, 1_048_576, 1_500_000, 512].map(short);
        assert_eq!(shorts, ["8k", "200k", "1M", "1M", "1.5M", "512"]);
        assert_eq!([400, 0, 2_500_000].map(dollars), ["$0.0004", "$0", "$2.50"]);
    }
}
