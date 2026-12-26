//! Adding a service: one skyarch knows, with a key, or the address of another; and giving one that is there another key
//! or address. It is asked for its models at once, which also shows whether the key and the address are right: until it
//! has answered nothing is kept, and what is typed stays to be corrected.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{Align, Orientation, glib};
use skyarch_system::Secret;
use skyarch_system::agents::{Agents, Looked, Offered, Service, SetUp, Wrong};
use skyarch_ui::{self as ui, Field, Select, Tone, Variant};

use crate::pieces::{away, persons};

/// Another address than those skyarch knows.
const OTHER: &str = "";
/// A free key of theirs isn't meant for this: their terms say what they do with what it's sent.
const GEMINI: &str = "Turn on billing at Google for this key first. With a free key, Google may use what you \
     send, and people there may read it.";

/// What an address can be.
const ADDRESS: &str = "Of a service on the internet, or a computer in your home: with its IP address, such as \
     http://192.168.1.20:8000, or its name if that ends in .local.";

/// What of a service is new.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum New {
    Key,
    Address,
}

type Done = Box<dyn Fn(&str, Vec<Offered>)>;

/// What the dialogs have in common: they ask the service, and say what is wrong where it can be put right.
struct Asking {
    dialog: ui::Dialog,
    agents: Arc<dyn Agents>,
    go: gtk::Button,
    /// Offered once a service turned out to have no list.
    anyway: gtk::Button,
    waits: gtk::Box,
    wait: gtk::Label,
    trouble: gtk::Label,
    at: Field,
    secret: Field,
    key: gtk::PasswordEntry,
    /// Whether the address can be corrected here.
    has_address: Cell<bool>,
    /// It is a service to add, which isn't there before.
    adds: bool,
    /// The dialog was closed, by the person or once it was done.
    closed: Cell<bool>,
    /// Gets the service's ID and its models.
    done: Done,
}

impl Asking {
    /// In `dialog`, whose fields come before and whose button is `go` (`Add`).
    fn new(
        dialog: ui::Dialog,
        go: &str,
        (at, secret, key): (Field, Field, gtk::PasswordEntry),
        agents: &Arc<dyn Agents>,
        done: impl Fn(&str, Vec<Offered>) + 'static,
    ) -> Rc<Asking> {
        let waits = gtk::Box::new(Orientation::Horizontal, 8);
        waits.append(&ui::spinner());
        let wait = ui::muted("");
        waits.append(&wait);
        waits.set_visible(false);
        let trouble = ui::muted("");
        trouble.add_css_class("ui-error");
        trouble.set_visible(false);
        dialog.body().append(&waits);
        dialog.body().append(&trouble);
        let anyway = ui::button(&format!("{go} without a list"), Variant::Outline);
        anyway.set_halign(Align::Start);
        anyway.set_visible(false);
        dialog.body().append(&anyway);
        dialog.add_cancel("Cancel");
        let adds = go == "Add";
        let go = dialog.add_action(go, Variant::Solid);
        Rc::new(Asking {
            dialog,
            agents: agents.clone(),
            go,
            anyway,
            waits,
            wait,
            trouble,
            at,
            secret,
            key,
            has_address: Cell::new(false),
            adds,
            closed: Cell::new(false),
            done: Box::new(done),
        })
    }

    /// Has `ask` ask with either button, given whether a list isn't needed.
    fn connect(self: &Rc<Self>, ask: impl Fn(&Rc<Asking>, bool) + 'static) {
        let ask = Rc::new(ask);
        for (button, anyway) in [(&self.go, false), (&self.anyway, true)] {
            let (this, ask) = (Rc::downgrade(self), ask.clone());
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    ask(&this, anyway);
                }
            });
        }
        // It lives as long as its window.
        let kept = RefCell::new(Some(self.clone()));
        self.dialog.window().connect_destroy(move |_| {
            if let Some(this) = kept.take() {
                this.closed.set(true);
            }
        });
        let pressed = self.go.clone();
        self.key.connect_activate(move |_| pressed.emit_clicked());
    }

    fn typed(&self) -> Option<Secret> {
        let typed = self.key.text().trim().to_owned();
        (!typed.is_empty()).then(|| Secret::new(typed))
    }

    fn set_waiting(&self, waits: bool) {
        self.waits.set_visible(waits);
        self.go.set_sensitive(!waits);
        self.anyway.set_sensitive(!waits);
        for field in [&self.at, &self.secret] {
            field.root().set_sensitive(!waits);
        }
    }

    /// Asks the service `new`, called `name`.
    fn ask(self: &Rc<Self>, new: SetUp, name: &str) {
        for field in [&self.at, &self.secret] {
            field.set_error(None);
        }
        self.trouble.set_visible(false);
        self.anyway.set_visible(false);
        self.wait
            .set_text(&format!("Asking {name} for its models…"));
        self.set_waiting(true);
        let (this, agents, key) = (self.clone(), self.agents.clone(), self.typed());
        glib::spawn_future_local(async move {
            let id = new.id.clone();
            let looked = away(move || agents.set_up(&new, key)).await;
            this.set_waiting(false);
            match looked {
                Some(Ok(Looked::Models(_))) if this.closed.get() => {
                    // Cancelled while it was asked: it isn't added after all.
                    if this.adds {
                        let agents = this.agents.clone();
                        away(move || agents.forget_service(&id)).await;
                    }
                }
                Some(Ok(Looked::Models(models))) => {
                    this.key.set_text("");
                    this.dialog.close();
                    (this.done)(&id, models);
                }
                Some(Ok(Looked::Wrong(wrong, why))) => this.say(wrong, &why),
                Some(Err(error)) => this.say(Wrong::Failed, &error.to_string()),
                None => {}
            }
        });
    }

    fn say(&self, wrong: Wrong, why: &str) {
        match wrong {
            Wrong::Key => {
                self.secret.set_error(Some(why));
                self.key.grab_focus();
            }
            Wrong::Address | Wrong::NoList if self.has_address.get() => {
                self.at.set_error(Some(why));
            }
            _ => {
                self.trouble.set_text(why);
                self.trouble.set_visible(true);
            }
        }
        self.anyway.set_visible(wrong == Wrong::NoList);
    }
}

/// Asks for a service to add; `added` gets its ID and its models once it is. `services` are those there are.
pub(crate) fn service(
    parent: &gtk::Window,
    services: &[Service],
    agents: &Arc<dyn Agents>,
    added: impl Fn(&str, Vec<Offered>) + 'static,
) -> ui::Dialog {
    let dialog = persons(ui::Dialog::new(parent, "Add a service", ""));
    let which = Select::new("Service");
    let mut choices: Vec<(&str, &str)> = services
        .iter()
        .filter(|service| service.takes_key && service.known && !service.is_added())
        .map(|service| (service.id.as_str(), service.name.as_str()))
        .collect();
    choices.push((OTHER, "Another address"));
    which.set_choices(&choices);
    which.choose(choices.first().map(|(id, _)| *id));

    let name = ui::input("office");
    let url = ui::input("https://models.example.com");
    let speaks = Select::new("Works like");
    speaks.set_choices(&[
        ("openai", "OpenAI's"),
        ("anthropic", "Anthropic's"),
        ("gemini", "Gemini's"),
    ]);
    speaks.choose(Some("openai"));
    let key = ui::password("Key");
    let named = Field::new("Name", &name);
    let at = Field::new("Address", &url).with_help(ADDRESS);
    let like = Field::new("Works like", speaks.root()).with_help("Most work like OpenAI's.");
    let secret = Field::new("Key", &key);
    let billing = ui::notice(GEMINI, Tone::Warning);
    let body = dialog.body();
    body.append(Field::new("Service", which.root()).root());
    for field in [&named, &at, &like, &secret] {
        body.append(field.root());
    }
    body.append(&billing);
    let fields = (at.clone(), secret.clone(), key.clone());
    let asking = Asking::new(dialog.clone(), "Add", fields, agents, added);

    let show = {
        let (named, like, asking) = (named.clone(), like.clone(), Rc::downgrade(&asking));
        move |id: &str| {
            let Some(asking) = asking.upgrade() else {
                return;
            };
            for field in [&named, &asking.at, &like] {
                field.root().set_visible(id == OTHER);
                field.set_error(None);
            }
            asking.has_address.set(id == OTHER);
            asking.trouble.set_visible(false);
            asking.anyway.set_visible(false);
            billing.set_visible(id == "gemini");
            asking.secret.set_error(None);
            asking.secret.set_help(key_help(id));
        }
    };
    show(&which.chosen().unwrap_or_default());
    which.connect_chosen(show);

    let services = services.to_vec();
    asking.connect(move |asking, anyway| {
        let known = which.chosen().unwrap_or_default();
        if let Some(service) = services.iter().find(|s| s.id == known && known != OTHER) {
            if asking.typed().is_none() {
                asking.secret.set_error(Some("Type or paste it first."));
                return;
            }
            let new = SetUp {
                id: known,
                url: service.url.clone(),
                ..SetUp::default()
            };
            asking.ask(new, &service.name);
            return;
        }
        let new = SetUp {
            id: id_of(&name.text()),
            url: url.text().trim().to_owned(),
            api: speaks.chosen().unwrap_or_default(),
            anyway,
            ..SetUp::default()
        };
        let taken = services.iter().any(|service| service.id == new.id);
        let (name, address) = (wrong_name(&new.id, taken), wrong_address(&new.url));
        named.set_error(name);
        asking.at.set_error(address);
        if name.or(address).is_none() {
            let id = new.id.clone();
            asking.ask(new, &id);
        }
    });
    dialog.present();
    dialog
}

/// Asks for a new key of `service`, or its new address; `done` as for one that is added.
pub(super) fn again(
    parent: &gtk::Window,
    service: &Service,
    what: New,
    agents: &Arc<dyn Agents>,
    done: impl Fn(&str, Vec<Offered>) + 'static,
) -> ui::Dialog {
    let name = &service.name;
    let title = match what {
        New::Address => format!("Address of {name}"),
        New::Key if service.has_key => format!("New key for {name}"),
        New::Key => format!("Key for {name}"),
    };
    let about = match what {
        New::Address => {
            "What you ask its models is sent there, and pictures of your screen.".into()
        }
        New::Key => {
            let to = match service.known {
                true => String::new(),
                false => format!("It is sent to {}. ", service.url),
            };
            let place = match service.has_key {
                true => "It takes the place of the one that is kept.",
                false => "",
            };
            format!("{to}{place}").trim_end().to_owned()
        }
    };
    let dialog = persons(ui::Dialog::new(parent, &title, &about));
    let url = ui::input("https://models.example.com");
    url.set_text(&service.url);
    let at = Field::new("Address", &url).with_help(ADDRESS);
    at.root().set_visible(what == New::Address);
    let key = ui::password("Key");
    let help = match what {
        New::Address => "The key for the old address isn't sent to another one: type it again.",
        New::Key if !service.known => "The one that belongs to this address.",
        New::Key => key_help(&service.id),
    };
    let secret = Field::new("Key", &key).with_help(help);
    secret.root().set_visible(service.takes_key);
    dialog.body().append(at.root());
    dialog.body().append(secret.root());
    if service.id == "gemini" {
        dialog.body().append(&ui::notice(GEMINI, Tone::Warning));
    }
    let fields = (at, secret, key);
    let asking = Asking::new(dialog.clone(), "Save", fields, agents, done);
    asking.has_address.set(what == New::Address);
    let pressed = asking.go.clone();
    url.connect_activate(move |_| pressed.emit_clicked());
    let service = service.clone();
    asking.connect(move |asking, anyway| {
        let to = match what {
            New::Address => url.text().trim().to_owned(),
            New::Key => service.url.clone(),
        };
        let address = wrong_address(&to).filter(|_| what == New::Address);
        asking.at.set_error(address);
        let missing = what == New::Key && asking.typed().is_none();
        asking
            .secret
            .set_error(missing.then_some("Type or paste it first."));
        if missing || address.is_some() {
            return;
        }
        let new = SetUp {
            id: service.id.clone(),
            from: match service.known {
                true => String::new(),
                false => service.url.clone(),
            },
            url: to,
            api: String::new(),
            anyway,
        };
        asking.ask(new, &service.name);
    });
    dialog.present();
    dialog
}

/// Where its key comes from.
fn key_help(service: &str) -> &'static str {
    match service {
        "openai" => "You get it at platform.openai.com. It is paid for there, by use.",
        "anthropic" => "You get it at platform.claude.com. It is paid for there, by use.",
        "gemini" => "You get it at aistudio.google.com. It is paid for there, by use.",
        "openrouter" => "You get it at openrouter.ai. It is paid for there, by use.",
        _ => "If it takes one.",
    }
}

fn wrong_name(id: &str, taken: bool) -> Option<&'static str> {
    if id.is_empty() {
        return Some("Give it a name.");
    }
    taken.then_some("There is a service of this name already.")
}

fn wrong_address(url: &str) -> Option<&'static str> {
    let whole = ["http://", "https://"]
        .iter()
        .any(|scheme| url.len() > scheme.len() && url.starts_with(scheme));
    (!whole).then_some("The address starts with http:// or https://.")
}

/// The name as an ID: letters, digits, `-`, `_` and `.`.
fn id_of(name: &str) -> String {
    let safe = |c: char| match c {
        c if c.is_ascii_alphanumeric() || matches!(c, '_' | '.') => c.to_ascii_lowercase(),
        _ => '-',
    };
    let id: String = name.trim().chars().map(safe).collect();
    id.trim_matches(['-', '.']).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_becomes_an_id() {
        assert_eq!(id_of(" My Office "), "my-office");
        assert_eq!(id_of("..a/b"), "a-b");
        assert_eq!(id_of("???"), "");
    }

    #[test]
    fn what_is_wrong_is_said_before_the_daemon_is_asked() {
        assert!(wrong_name("", false).is_some());
        assert!(wrong_name("openai", true).is_some());
        assert!(wrong_name("office", false).is_none());
        for wrong in ["", "https://", "ftp://x"] {
            assert!(wrong_address(wrong).is_some(), "{wrong}");
        }
        assert!(wrong_address("http://10.0.0.2:8000").is_none());
    }
}
