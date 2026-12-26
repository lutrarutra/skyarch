//! Choosing the models of a service: those it says it has. Where it has no list, by their names.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{Align, Orientation, glib};
use skyarch_system::agents::{About, Agents, Looked, Offered, Service, Wrong};
use skyarch_ui::{self as ui, Field, Row, Variant};

use super::facts;
use crate::pieces::{Switch, away, persons};

/// How many are shown at once: OpenRouter has hundreds, and nobody reads them all.
const MOST: usize = 40;
/// How many are suggested.
const SUGGESTED: usize = 3;

struct Chooser {
    agents: Arc<dyn Agents>,
    service: String,
    search: gtk::SearchEntry,
    list: gtk::Box,
    waits: gtk::Box,
    note: gtk::Label,
    /// What is wrong, below the list: it is seen wherever that is scrolled to.
    wrong: gtk::Label,
    again: gtk::Button,
    hand: gtk::Box,
    /// What the service offers, and what is added.
    offered: RefCell<Vec<Offered>>,
    chosen: RefCell<Vec<Offered>>,
    /// It has a list, and it came.
    listed: Cell<bool>,
    changed: Box<dyn Fn()>,
}

/// Asks which models of `service` the agents may use; `changed` after each that is added or taken off. `offered`: what
/// it has, if it was just asked; empty where it has no list.
pub(crate) fn models(
    parent: &gtk::Window,
    service: &Service,
    agents: &Arc<dyn Agents>,
    offered: Option<Vec<Offered>>,
    changed: impl Fn() + 'static,
) -> ui::Dialog {
    let dialog = persons(ui::Dialog::new(
        parent,
        &format!("Models of {}", service.name),
        "The agents can use those that are on.",
    ));
    let search = ui::search("Search");
    dialog.body().append(&search);
    let waits = gtk::Box::new(Orientation::Horizontal, 8);
    waits.append(&ui::spinner());
    waits.append(&ui::muted(&format!(
        "Asking {} for its models…",
        service.name
    )));
    let holder = gtk::Box::new(Orientation::Vertical, 8);
    holder.append(&waits);
    let list = gtk::Box::new(Orientation::Vertical, 8);
    holder.append(&list);
    let note = ui::muted("");
    holder.append(&note);
    let again = ui::button("Try again", Variant::Outline);
    again.set_halign(Align::Start);
    holder.append(&again);
    let hand = gtk::Box::new(Orientation::Vertical, 12);
    holder.append(&hand);
    let scrolled = ui::scrolled(&holder);
    scrolled.set_hscrollbar_policy(gtk::PolicyType::Never);
    scrolled.set_min_content_height(360);
    dialog.body().append(&scrolled);
    let wrong = ui::muted("");
    wrong.add_css_class("ui-error");
    wrong.set_visible(false);
    dialog.body().append(&wrong);
    let done = dialog.add_action("Done", Variant::Solid);
    let of = |m: &skyarch_system::agents::ServiceModel| Offered {
        id: m.model.clone(),
        title: m.title.clone(),
        about: m.about.clone(),
    };
    let chooser = Rc::new(Chooser {
        agents: agents.clone(),
        service: service.id.clone(),
        search,
        list,
        waits,
        note,
        wrong,
        again,
        hand,
        offered: RefCell::default(),
        chosen: RefCell::new(service.models.iter().map(of).collect()),
        listed: Cell::new(false),
        changed: Box::new(changed),
    });
    chooser.type_by_hand();
    let this = Rc::downgrade(&chooser);
    chooser.search.connect_search_changed(move |_| {
        if let Some(this) = this.upgrade() {
            this.show();
        }
    });
    let this = Rc::downgrade(&chooser);
    chooser.again.connect_clicked(move |_| {
        if let Some(this) = this.upgrade() {
            this.ask();
        }
    });
    match offered {
        Some(offered) if offered.is_empty() => chooser.took(Ok(Looked::Wrong(
            Wrong::NoList,
            format!("{} has no list of its models.", service.name),
        ))),
        Some(offered) => chooser.took(Ok(Looked::Models(offered))),
        None => chooser.ask(),
    }
    let (closed, this) = (dialog.clone(), Rc::downgrade(&chooser));
    done.connect_clicked(move |_| {
        let none = |this: &Rc<Chooser>| this.chosen.borrow().is_empty();
        match this.upgrade().filter(none) {
            // Leaving is still possible, with Escape.
            Some(this) => {
                this.say("Turn on at least one: without a model there is nothing to ask.")
            }
            None => closed.close(),
        }
    });
    // It lives as long as its window.
    let kept = RefCell::new(Some(chooser));
    dialog.window().connect_destroy(move |_| {
        kept.take();
    });
    dialog.present();
    dialog
}

impl Chooser {
    /// Asks the service for its list.
    fn ask(self: &Rc<Self>) {
        self.again.set_visible(false);
        self.hand.set_visible(false);
        self.note.set_visible(false);
        self.wrong.set_visible(false);
        self.waits.set_visible(true);
        self.show();
        let (agents, id) = (self.agents.clone(), self.service.clone());
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let looked = away(move || agents.offered(&id)).await;
            if let (Some(this), Some(looked)) = (this.upgrade(), looked) {
                this.took(looked);
            }
        });
    }

    fn took(self: &Rc<Self>, looked: Result<Looked, skyarch_system::Error>) {
        self.waits.set_visible(false);
        self.again.set_visible(false);
        self.hand.set_visible(false);
        self.listed.set(false);
        let wrong = match looked {
            Ok(Looked::Models(offered)) => {
                *self.offered.borrow_mut() = offered;
                self.listed.set(true);
                None
            }
            Ok(Looked::Wrong(wrong, why)) => Some((wrong, why)),
            Err(error) => Some((Wrong::Failed, error.to_string())),
        };
        self.show();
        match wrong {
            None => {}
            Some((Wrong::NoList, why)) => {
                self.hand.set_visible(true);
                self.note.set_text(&format!("{why} Type the names."));
                self.note.set_visible(true);
            }
            Some((_, why)) => {
                self.again.set_visible(true);
                self.say(&why);
            }
        }
    }

    fn say(&self, wrong: &str) {
        self.wrong.set_text(wrong);
        self.wrong.set_visible(true);
    }

    /// The last way, for a service without a list.
    fn type_by_hand(self: &Rc<Self>) {
        let name = ui::input("Its exact name");
        let window = ui::input("32768");
        let named = Field::new("Model", &name);
        let size = Field::new("Window size", &window)
            .with_help("How many tokens it can read at once. Leave it empty if you don't know.");
        let add = ui::button("Add", Variant::Outline);
        add.set_halign(Align::Start);
        self.hand.append(named.root());
        self.hand.append(size.root());
        self.hand.append(&add);
        self.hand.set_visible(false);
        for entry in [&name, &window] {
            let pressed = add.clone();
            entry.connect_activate(move |_| pressed.emit_clicked());
        }
        let this = Rc::downgrade(self);
        add.connect_clicked(move |_| {
            let typed = name.text().trim().to_owned();
            let tokens = tokens(&window.text());
            named.set_error(typed.is_empty().then_some("Type its name first."));
            size.set_error(tokens.is_err().then_some("A number, such as 32768."));
            let (Some(this), Ok(tokens), false) = (this.upgrade(), tokens, typed.is_empty()) else {
                return;
            };
            name.set_text("");
            window.set_text("");
            let model = Offered {
                id: typed,
                title: None,
                about: About {
                    window: tokens,
                    ..About::default()
                },
            };
            this.turn(&model, true);
        });
    }

    fn show(self: &Rc<Self>) {
        let words = self.search.text().trim().to_owned();
        let (offered, chosen) = (self.offered.borrow().clone(), self.chosen.borrow().clone());
        let found = matching(&offered, &chosen, &words);
        self.search
            .set_visible(self.listed.get() && offered.len() > 1);
        ui::clear(&self.list);
        let group = |heading: &str, models: &[Offered]| {
            if models.is_empty() {
                return;
            }
            if !heading.is_empty() {
                self.list.append(&ui::heading(heading));
            }
            let rows = ui::list();
            for model in models {
                rows.append(&self.row(model, chosen.iter().any(|one| one.id == model.id)));
            }
            self.list.append(&rows);
        };
        let named = !found.suggested.is_empty();
        group("Suggested", &found.suggested);
        group(if named { "All" } else { "" }, &found.models);
        let mut notes = Vec::new();
        if found.more > 0 {
            notes.push(format!("And {} more. Search to find them.", found.more));
        }
        if self.listed.get() && found.models.is_empty() && !named {
            notes.push("No model of this name.".into());
        }
        let priced = |one: &Offered| one.about.price.is_some();
        if found.suggested.iter().chain(&found.models).any(priced) {
            notes.push("Prices are for a million tokens.".into());
        }
        if self.listed.get() {
            self.note.set_text(&notes.join(" "));
            self.note.set_visible(!notes.is_empty());
        }
    }

    fn row(self: &Rc<Self>, model: &Offered, on: bool) -> gtk::Box {
        let this = Rc::downgrade(self);
        let model_ = model.clone();
        let switch = Switch::new(move |on| {
            if let Some(this) = this.upgrade() {
                this.turn(&model_, on);
            }
        });
        switch.show(on);
        let (name, exact) = match &model.title {
            Some(title) => (title.as_str(), Some(model.id.as_str())),
            None => (model.id.as_str(), None),
        };
        let about = facts(exact, &model.about, model.about.pictures);
        Row::new(name, &about).with(switch.widget()).root().clone()
    }

    fn turn(self: &Rc<Self>, model: &Offered, on: bool) {
        let (agents, name) = (
            self.agents.clone(),
            format!("{}/{}", self.service, model.id),
        );
        // What the service tells itself isn't the person's word.
        let window = model.about.window.filter(|_| !self.listed.get());
        let (this, model) = (Rc::downgrade(self), model.clone());
        glib::spawn_future_local(async move {
            let done = away(move || match on {
                true => agents.add_model(&name, window),
                false => agents.remove_model(&name),
            })
            .await;
            let Some(this) = this.upgrade() else { return };
            match done {
                Some(Ok(())) => {
                    let mut chosen = this.chosen.borrow_mut();
                    chosen.retain(|one| one.id != model.id);
                    if on {
                        chosen.push(model);
                    }
                    drop(chosen);
                    this.wrong.set_visible(false);
                    // A list stays as it is under the pointer.
                    if !this.listed.get() {
                        this.show();
                    }
                    (this.changed)();
                }
                Some(Err(error)) => {
                    this.show();
                    this.say(&error.to_string());
                }
                None => {}
            }
        });
    }
}

/// A number of tokens as people type it, or none.
fn tokens(typed: &str) -> Result<Option<u64>, ()> {
    let digits: String = typed
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '.' | ',' | '\''))
        .collect();
    if digits.is_empty() {
        return Ok(None);
    }
    match digits.parse() {
        Ok(count @ 1..) => Ok(Some(count)),
        _ => Err(()),
    }
}

/// What a search shows.
#[derive(Debug, Default)]
struct Found {
    suggested: Vec<Offered>,
    models: Vec<Offered>,
    /// How many more there are.
    more: usize,
}

/// The models to show for the search `words`: those that are on first, then in the order of the service. Those that write
/// no text are left out, where the service says so. Without a search and with none on, the first that it says see
/// pictures are suggested, but not those that it says have no tools or end soon.
fn matching(offered: &[Offered], chosen: &[Offered], words: &str) -> Found {
    let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    let fits = |one: &&Offered| {
        let title = one.title.as_deref().unwrap_or_default();
        let name = format!("{} {title}", one.id).to_lowercase();
        words.iter().all(|word| name.contains(word.as_str()))
    };
    let writes = |one: &&Offered| one.about.chats != Some(false);
    let good = |one: &&Offered| {
        let about = &one.about;
        about.pictures == Some(true) && about.tools != Some(false) && about.until.is_none()
    };
    let suggested: Vec<Offered> = match words.is_empty() && chosen.is_empty() {
        true => {
            let good = offered.iter().filter(writes).filter(good);
            good.take(SUGGESTED).cloned().collect()
        }
        false => Vec::new(),
    };
    // Where all there is would be suggested, that says nothing.
    let suggested = match suggested.len() < offered.iter().filter(writes).count() {
        true => suggested,
        false => Vec::new(),
    };
    let mut models: Vec<Offered> = chosen.iter().filter(fits).cloned().collect();
    models.sort_by(|one, other| one.id.cmp(&other.id));
    let shown = |one: &&Offered| {
        let is = |other: &Offered| other.id == one.id;
        !chosen.iter().any(is) && !suggested.iter().any(is)
    };
    let rest = offered.iter().filter(writes).filter(shown);
    models.extend(rest.filter(fits).cloned());
    let more = models.len().saturating_sub(MOST);
    models.truncate(MOST);
    Found {
        suggested,
        models,
        more,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(id: &str) -> Offered {
        Offered {
            id: id.to_owned(),
            title: id.strip_prefix("gpt-").map(|rest| format!("GPT {rest}")),
            about: About::default(),
        }
    }

    fn ids(found: &[Offered]) -> Vec<&str> {
        found.iter().map(|one| one.id.as_str()).collect()
    }

    #[test]
    fn those_that_are_added_come_first() {
        let names = |names: &[&str]| names.iter().map(|id| one(id)).collect::<Vec<_>>();
        let offered = names(&["gpt-6-luna", "gpt-6-sol", "gpt-5"]);
        let chosen = names(&["gpt-6-sol", "older"]);
        let all = matching(&offered, &chosen, "");
        // The rest as the service has them.
        assert_eq!(
            ids(&all.models),
            ["gpt-6-sol", "older", "gpt-6-luna", "gpt-5"]
        );
        let luna = matching(&offered, &chosen, "GPT luna");
        assert_eq!(ids(&luna.models), ["gpt-6-luna"]);
        let many: Vec<Offered> = (0..100).map(|i| one(&format!("m{i:03}"))).collect();
        let found = matching(&many, &[], "");
        assert_eq!((found.models.len(), found.more), (MOST, 100 - MOST));
        // Nothing is said of them, so nothing is suggested.
        assert!(found.suggested.is_empty());
    }

    #[test]
    fn what_is_suggested_is_what_the_service_says_fits() {
        let with = |id: &str, change: fn(&mut About)| {
            let mut one = one(id);
            one.about.pictures = Some(true);
            change(&mut one.about);
            one
        };
        let offered = [
            with("blind", |about| about.pictures = Some(false)),
            with("painter", |about| about.chats = Some(false)),
            with("no-tools", |about| about.tools = Some(false)),
            with("ends", |about| about.until = Some("2027-01-01".into())),
            with("untold", |about| about.pictures = None),
            with("a", |about| about.tools = Some(true)),
            with("b", |_| {}),
            with("c", |_| {}),
            with("d", |_| {}),
        ];
        let found = matching(&offered, &[], "");
        assert_eq!(ids(&found.suggested), ["a", "b", "c"]);
        assert_eq!(
            ids(&found.models),
            ["blind", "no-tools", "ends", "untold", "d"]
        );
        // Once one is on, or something is looked for, there is one list.
        assert!(matching(&offered, &[one("d")], "").suggested.is_empty());
        let found = matching(&offered, &[], "a");
        assert!(found.suggested.is_empty());
        assert!(!ids(&found.models).contains(&"painter"));
        assert!(matching(&offered[5..7], &[], "").suggested.is_empty());
    }

    #[test]
    fn a_window_is_typed_as_people_write_numbers() {
        assert_eq!(tokens(" "), Ok(None));
        assert_eq!(tokens("32 768"), Ok(Some(32_768)));
        assert_eq!(tokens("200,000"), Ok(Some(200_000)));
        for wrong in ["0", "big", "-5", "32k"] {
            assert_eq!(tokens(wrong), Err(()), "{wrong}");
        }
    }
}
