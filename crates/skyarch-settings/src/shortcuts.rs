//! Shortcuts: all that Hyprland has, in groups, with a search. The keys of skyarch's are changed by
//! pressing others; keys that something else has can be swapped with it. The user can add shortcuts that open an
//! application. What their own Hyprland config has is shown and left alone.
//!
//! What there is and what is changed is skyarchd's (`Desktop1`); which keys can be is in [`skyarch_system`].

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Align, Orientation, glib};
use skyarch_system::desktop::Desktop;
use skyarch_system::keys::Keys;
use skyarch_system::shortcuts::{Changes, Other, Shortcut, opening};
use skyarch_system::super_key;
use skyarch_ui::{self as ui, Dialog, Field, Row, Select, Toasts, Variant};

use crate::choose::{Keeper, caps, title};
use crate::pieces::{Following, Place, Rows, Warning, asks_shell, away, window_of};

/// The groups as the configuration names them, in the page's order.
const GROUPS: [(&str, &str); 8] = [
    ("own", "Your own"),
    ("apps", "Apps"),
    ("windows", "Windows"),
    ("workspaces", "Workspaces"),
    ("agent", "Agent"),
    ("screenshots", "Screenshots"),
    ("sound", "Sound and brightness"),
    ("desktop", "Lock, log out, power menu and status"),
];
const ICON: &str = "lucide-zap-symbolic";

/// One line of the page.
#[derive(Debug, Clone, PartialEq)]
enum Line {
    /// With the name of the application, for one of the user's own.
    Ours(Shortcut, Option<String>),
    Other(Other),
}

/// The page. Keep it for as long as its [`root`](Self::root) is shown.
#[derive(Debug)]
pub struct ShortcutsPage {
    place: Place,
    keeper: Rc<Keeper>,
    warning: Warning,
    search: gtk::SearchEntry,
    groups: Vec<(gtk::Box, Rows<Line>)>,
    theirs: (gtk::Box, Rows<Line>),
    /// Says that nothing is found.
    nothing: gtk::Label,
    reset: gtk::Button,
    following: RefCell<Option<Following>>,
}

impl ShortcutsPage {
    pub fn new(toasts: &Toasts) -> Rc<ShortcutsPage> {
        let this = Rc::new_cyclic(|this: &std::rc::Weak<ShortcutsPage>| {
            let page = gtk::Box::new(Orientation::Vertical, 12);
            let warning = Warning::default();
            page.append(warning.root());
            let start = ui::button("Start", Variant::Outline);
            ui::speak(&start, "Start the tour of the basic shortcuts");
            let told = toasts.clone();
            start.connect_clicked(move |_| {
                asks_shell("show-setup", Some("shortcuts".to_owned()), &told)
            });
            let tour = ui::list();
            let about = "Try the basic ones, one at a time, on two windows to practise on.";
            tour.append(Row::new("Tour", about).with(&start).root());
            page.append(&tour);
            let search = ui::search("Search by what it does or by its keys");
            let asked = this.clone();
            search.connect_search_changed(move |_| {
                if let Some(this) = asked.upgrade() {
                    this.show_lines();
                }
            });
            page.append(&search);
            let group = |name: &str, about: &str| {
                let part = gtk::Box::new(Orientation::Vertical, 12);
                part.append(&ui::heading(name));
                if !about.is_empty() {
                    part.append(&ui::muted(about));
                }
                let rows = Rows::new();
                part.append(rows.list());
                part.set_visible(false);
                page.append(&part);
                (part, rows)
            };
            let mut groups = Vec::new();
            for (id, title) in GROUPS {
                groups.push(group(title, ""));
                if id == "own" {
                    let add = ui::button_with_icon(
                        "lucide-plus-symbolic",
                        "Add a shortcut",
                        Variant::Outline,
                    );
                    add.set_halign(Align::Start);
                    let asked = this.clone();
                    add.connect_clicked(move |_| {
                        if let Some(this) = asked.upgrade() {
                            this.ask_for_app();
                        }
                    });
                    page.append(&add);
                }
            }
            let theirs = group(
                "From your Hyprland config",
                "These are changed in ~/.config/hypr.",
            );
            let nothing = ui::muted("No shortcut is found.");
            nothing.set_visible(false);
            page.append(&nothing);
            let reset = ui::button("Reset all", Variant::Outline);
            reset.set_halign(Align::Start);
            reset.set_visible(false);
            let asked = this.clone();
            reset.connect_clicked(move |_| {
                if let Some(this) = asked.upgrade() {
                    this.ask_to_reset_all();
                }
            });
            page.append(&reset);
            ShortcutsPage {
                place: Place::new(&page),
                keeper: Keeper::new(toasts),
                warning,
                search,
                groups,
                theirs,
                nothing,
                reset,
                following: RefCell::default(),
            }
        });
        let start = |this: &Rc<ShortcutsPage>| {
            *this.following.borrow_mut() = Some(this.follow());
        };
        this.place.connect_again(&this, start);
        start(&this);
        this
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    /// Follows the daemon from now on.
    fn follow(self: &Rc<Self>) -> Following {
        let page = Rc::downgrade(self);
        self.keeper.follow(move |told| {
            let Some(this) = page.upgrade() else { return };
            match told {
                Ok(()) => this.show(),
                Err(error) => this.place.show_error(ICON, &error),
            }
        })
    }

    fn show(self: &Rc<Self>) {
        {
            let now = self.keeper.now();
            self.warning.show(&now.problems.join(" "));
            self.reset.set_visible(!now.reset_all().is_empty());
        }
        self.place.show_page();
        self.show_lines();
        // The row that was changed is another one now.
        let Some(name) = self.keeper.take_changed() else {
            return;
        };
        let rows = self.groups.iter().map(|(_, rows)| rows.list());
        let row = rows.filter_map(|list| child_named(list, &name)).next();
        if let Some(button) = row.as_ref().and_then(first_button) {
            button.grab_focus();
        }
    }

    /// Those that the search finds.
    fn show_lines(self: &Rc<Self>) {
        let (now, apps) = (self.keeper.now(), self.keeper.apps());
        let search = self.search.text().to_lowercase();
        let wanted: Vec<&str> = search
            .split(|c: char| c.is_whitespace() || c == '+')
            .filter(|w| !w.is_empty())
            .collect();
        let mut any = false;
        let mut fill = |(part, rows): &(gtk::Box, Rows<Line>), title: &str, lines: Vec<Line>| {
            let lines: Vec<Line> = lines
                .into_iter()
                .filter(|line| found(line, title, &wanted))
                .collect();
            part.set_visible(!lines.is_empty());
            any |= !lines.is_empty();
            rows.show(lines, |line| self.row(line));
        };
        for ((id, title), group) in GROUPS.iter().zip(&self.groups) {
            let own = |one: &&Shortcut| {
                one.group == *id
                    || (*id == "desktop" && !GROUPS.iter().any(|(id, _)| one.group == *id))
            };
            let mut lines: Vec<Line> = now
                .shortcuts
                .iter()
                .filter(own)
                .map(|one| {
                    Line::Ours(
                        one.clone(),
                        one.app().and_then(|app| apps.get(app).cloned()),
                    )
                })
                .collect();
            if *id == "agent" {
                lines.extend(
                    now.others
                        .iter()
                        .filter(|other| other.ours)
                        .cloned()
                        .map(Line::Other),
                );
            }
            fill(group, title, lines);
        }
        let theirs = now.others.iter().filter(|other| !other.ours);
        fill(
            &self.theirs,
            "your hyprland config",
            theirs.cloned().map(Line::Other).collect(),
        );
        self.nothing.set_visible(!any && !wanted.is_empty());
    }

    fn row(self: &Rc<Self>, line: &Line) -> gtk::Widget {
        match line {
            Line::Ours(shortcut, app) => self.own_row(shortcut, app.as_deref()),
            Line::Other(other) => {
                if other.ours {
                    return voice_row(other);
                }
                let (name, detail) = match other.description.as_str() {
                    "" => ("A shortcut without a description", ""),
                    words => (words, ""),
                };
                let keys = gtk::Label::new(Some(&other.shown));
                keys.add_css_class("ui-key");
                Row::new(name, detail).with(&keys).root().clone().upcast()
            }
        }
    }

    fn own_row(self: &Rc<Self>, shortcut: &Shortcut, app: Option<&str>) -> gtk::Widget {
        let title = title(shortcut, app);
        let (keys, mut detail) = (shortcut.keys(), String::new());
        if shortcut.app().is_some() && app.is_none() {
            detail = "It isn't installed".into();
        }
        if keys.is_empty() && !shortcut.changed && !shortcut.defaults().is_empty() {
            detail = "Turned off in your Hyprland config".into();
        }
        if let Some(other) = self.also_theirs(&keys) {
            detail = format!("The same keys do something else too: {other}");
        }
        let mut row = Row::new(&title, &detail);
        if shortcut.app().is_some() {
            let remove = ui::icon_button(
                "lucide-trash-2-symbolic",
                &format!("Remove the shortcut: {title}"),
            );
            let (page, name) = (Rc::downgrade(self), shortcut.name.clone());
            remove.connect_clicked(move |_| {
                if let Some(page) = page.upgrade() {
                    page.keeper.change(Changes::from([(name.clone(), None)]));
                }
            });
            row = row.with(&remove);
        } else if shortcut.is_changed() {
            let reset = ui::button("Reset", Variant::Ghost);
            let words = match &shortcut.defaults()[..] {
                [] => format!("{title}: turn it off again"),
                keys => format!("{title}: use {} again", spoken(keys)),
            };
            reset.set_tooltip_text(Some(&words));
            ui::speak(&reset, &words);
            let (page, name) = (Rc::downgrade(self), shortcut.name.clone());
            reset.connect_clicked(move |_| {
                if let Some(page) = page.upgrade()
                    && let Some(window) = window_of(page.root())
                {
                    page.keeper.ask_to_reset(&window, &name);
                }
            });
            row = row.with(&reset);
        }
        let choose = |at: Option<usize>, face: &gtk::Widget, words: String| {
            let button = gtk::Button::new();
            ui::dress(&button, Variant::Outline, ui::Size::default());
            button.set_child(Some(face));
            ui::speak(&button, &words);
            let (page, name) = (Rc::downgrade(self), shortcut.name.clone());
            button.connect_clicked(move |_| {
                if let Some(page) = page.upgrade()
                    && let Some(window) = window_of(page.root())
                {
                    page.keeper.choose(&window, &name, at);
                }
            });
            button
        };
        // Beside each other they'd squeeze the words.
        let all = gtk::Box::new(Orientation::Vertical, 4);
        all.set_halign(Align::End);
        for (at, one) in keys.iter().enumerate() {
            let words = format!("{title}: {}. Choose other keys", one.spoken());
            let button = choose(Some(at), caps(one).upcast_ref(), words);
            button.set_halign(Align::End);
            all.append(&button);
        }
        if keys.is_empty() {
            let off = ui::muted("Off");
            all.append(&choose(
                None,
                off.upcast_ref(),
                format!("{title}: off. Choose keys"),
            ));
        }
        let row = row.with(&all).root().clone();
        row.set_widget_name(&shortcut.name);
        row.upcast()
    }

    /// What else happens with the same keys, by the user's own config or the key to talk with.
    fn also_theirs(&self, keys: &[Keys]) -> Option<String> {
        let now = self.keeper.now();
        let other = now.others.iter().find(|other| {
            let its = other.keys.as_deref().and_then(Keys::parse);
            its.is_some_and(|its| keys.iter().any(|keys| keys.meets(&its)))
        })?;
        Some(match other.description.as_str() {
            "" => "a shortcut of your Hyprland config".into(),
            words => words.to_owned(),
        })
    }

    /// Asks which application to open, then for the keys.
    fn ask_for_app(self: &Rc<Self>) {
        let Some(window) = window_of(self.root()) else {
            return;
        };
        let dialog = Dialog::new(&window, "Add a shortcut", "It opens an app.");
        let app = Select::searchable("App to open");
        let now = self.keeper.now();
        let mut apps: Vec<(String, String)> = self.keeper.apps().clone().into_iter().collect();
        // One that has a shortcut gets other keys in its row.
        apps.retain(|(id, _)| opening(id).is_some_and(|name| now.find(&name).is_none()));
        apps.sort_by_key(|(id, name)| (name.to_lowercase(), id.clone()));
        app.set_choices(&apps);
        let field = Rc::new(Field::new("App", app.root()));
        dialog.body().append(field.root());
        dialog.add_cancel("Cancel");
        let next = dialog.add_action("Choose keys", Variant::Solid);
        let (page, closed) = (Rc::downgrade(self), dialog.window().downgrade());
        next.connect_clicked(move |_| {
            let (Some(page), Some(window)) = (page.upgrade(), closed.upgrade()) else {
                return;
            };
            let chosen = app.chosen();
            let Some((id, name)) =
                chosen.and_then(|id| Some((opening(&id)?, page.keeper.apps().get(&id)?.clone())))
            else {
                field.set_error(Some("Choose an app."));
                return;
            };
            window.close();
            if let Some(parent) = window_of(page.root()) {
                let title = format!("Open {name}");
                page.keeper.choose_first(&parent, &id, &title);
            }
        });
        dialog.present();
    }

    fn ask_to_reset_all(self: &Rc<Self>) {
        let Some(window) = window_of(self.root()) else {
            return;
        };
        let now = self.keeper.now();
        let changes = now.reset_all();
        let gone = changes
            .keys()
            .filter_map(|name| now.find(name))
            .filter(|one| one.app().is_some());
        let gone: Vec<String> = gone.map(|one| self.keeper.said(one)).collect();
        drop(now);
        let mut about = "All of skyarch's shortcuts get their first keys again.".to_owned();
        if gone.is_empty() {
            about.push_str(" Your own stay.");
        } else {
            about.push_str(&format!(
                " These of your own have such keys and go: {}.",
                gone.join("; ")
            ));
        }
        let page = Rc::downgrade(self);
        ui::confirm(
            &window,
            "Reset all shortcuts?",
            &about,
            "Reset all",
            move || {
                if let Some(page) = page.upgrade() {
                    page.keeper.change(changes);
                }
            },
        );
    }
}

/// Has `row` say which keys do the same as its button, whenever it comes into view.
pub(crate) fn say_keys(row: Row, name: &'static str) {
    let root = row.root().clone();
    // It has the root itself: let go with the window.
    let row = Rc::new(RefCell::new(Some(row)));
    let gone = row.clone();
    root.connect_unrealize(move |_| {
        gone.take();
    });
    root.connect_map(move |_| {
        let Some(row) = row.borrow().clone() else {
            return;
        };
        glib::spawn_future_local(async move {
            let all = away(|| Desktop::session()?.shortcuts()).await;
            let Some(Ok(all)) = all else { return };
            let keys = all.find(name).map(Shortcut::keys).unwrap_or_default();
            row.set_detail(&match keys.first() {
                Some(keys) => format!("{} does the same", keys.words()),
                None => String::new(),
            });
        });
    });
}

/// The keys to talk and to dictate with, and what drops what is said: they are chosen on another page.
fn voice_row(other: &Other) -> gtk::Widget {
    let button = gtk::Button::new();
    ui::dress(&button, Variant::Outline, ui::Size::default());
    let keys = other.keys.as_deref().and_then(Keys::parse);
    let face: gtk::Widget = match &keys {
        Some(keys) => caps(keys).upcast(),
        None => gtk::Label::new(Some(&other.shown)).upcast(),
    };
    button.set_child(Some(&face));
    let spoken = keys.map_or_else(|| other.shown.clone(), |keys| keys.spoken());
    let words = format!("{}: {spoken}. Go to Voice", other.description);
    ui::speak(&button, &words);
    button.set_tooltip_text(Some("Change this key in Voice"));
    button.set_action_name(Some("win.page"));
    button.set_action_target_value(Some(&"voice".to_variant()));
    let row = Row::new(&other.description, "Chosen in Voice");
    row.with(&button).root().clone().upcast()
}

fn spoken(keys: &[Keys]) -> String {
    match keys {
        [] => "no keys".into(),
        keys => keys
            .iter()
            .map(Keys::spoken)
            .collect::<Vec<_>>()
            .join(" or "),
    }
}

/// Whether all of the words are in what the line says, its group's title or its keys.
fn found(line: &Line, group: &str, words: &[&str]) -> bool {
    let (what, keys) = match line {
        Line::Ours(shortcut, app) => {
            let title = title(shortcut, app.as_deref());
            let keys: Vec<String> = shortcut.keys().iter().map(Keys::words).collect();
            let keys = if keys.is_empty() {
                "off".into()
            } else {
                keys.join(" ")
            };
            (title, keys)
        }
        Line::Other(other) => (other.description.clone(), other.shown.clone()),
    };
    let text = format!("{group} {what}").to_lowercase();
    let keys = keys.to_lowercase();
    let mut keys: Vec<&str> = keys
        .split([' ', '+', ','])
        .filter(|key| !key.is_empty())
        .collect();
    // By any of its names, whichever this computer shows.
    if keys.iter().any(|key| super_key::FOUND_BY.contains(key)) {
        keys.extend(super_key::FOUND_BY);
    }
    words.iter().all(|word| {
        // A letter is a key, not a part of a word.
        keys.contains(word)
            || (word.chars().count() > 1
                && (text.contains(word) || keys.iter().any(|k| k.starts_with(word))))
    })
}

fn child_named(list: &gtk::Box, name: &str) -> Option<gtk::Widget> {
    let mut child = list.first_child();
    while let Some(widget) = child {
        if widget.widget_name() == name {
            return Some(widget);
        }
        child = widget.next_sibling();
    }
    None
}

/// The button with its keys: the last one of a row.
fn first_button(row: &gtk::Widget) -> Option<gtk::Widget> {
    let mut child = row.last_child();
    while let Some(widget) = child {
        if widget.is::<gtk::Button>() {
            return Some(widget);
        }
        if let Some(button) = first_button(&widget) {
            return Some(button);
        }
        child = widget.prev_sibling();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_is_found_by_what_it_does_and_by_its_keys() {
        let line = |description: &str, keys: &str| {
            let shortcut = Shortcut {
                description: description.into(),
                keys: keys.into(),
                ..Shortcut::default()
            };
            Line::Ours(shortcut, None)
        };
        let close = line("Close the window", "SUPER + C");
        let found =
            |line: &Line, text: &str| found(line, "Windows", &text.split(' ').collect::<Vec<_>>());
        for mac in [true, false] {
            super_key::as_on_mac(mac);
            for text in [
                "close",
                "window clo",
                "super c",
                "windows",
                "sup c",
                "cmd c",
                "command c",
                "⌘ c",
            ] {
                assert!(found(&close, text), "{text}");
            }
            assert!(!found(&line("Copy", "CTRL + C"), "command c"));
        }
        // C is in "Close" too, but W isn't its key.
        for text in ["super w", "ctrl c", "open"] {
            assert!(!found(&close, text), "{text}");
        }
        assert!(found(
            &line("Go to workspace 1 to 10", "SUPER + digits"),
            "workspace"
        ));
        assert!(found(&line("Hide it", "none"), "off"));
    }
}
