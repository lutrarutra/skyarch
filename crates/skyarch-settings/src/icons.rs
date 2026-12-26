//! The icons of the apps: which set is in use with the light and with the dark theme, the sets there are, and what is in
//! each.
//!
//! What a set has comes from its files (`skyarch-icons`), read anew when these change. The choice is two keys of the
//! shell's settings; the shell makes the desktop's icon theme of it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Align, Orientation, gio, glib};
use skyarch_apps::Apps;
use skyarch_draw::Themes;
use skyarch_icons::theme::{PLAIN, is_ours};
use skyarch_icons::{Icon, Key, Named, Picture, Set, Sets, key};
use skyarch_ui::{self as ui, Dialog, Field, Row, Select, Toasts, Tone, Variant};

use crate::app_icon::FALLBACK;
use crate::icon_drafts::{self as drafts, Does, DraftsPart};
use crate::logo::{self, looks_dark};
use crate::pieces::{Place, Rows, Switch, away, persons, window_of};

const ICON: &str = "lucide-image-symbolic";
const SHELL: &str = "ai.skyarch.Shell";
const INTERFACE: &str = "org.gnome.desktop.interface";
const THEME: &str = "icon-theme";
const BEFORE: &str = "icons-before";
/// The choice for the light and for the dark theme, and its name.
const CHOSEN: [(&str, &str); 2] = [
    ("icons-light", "With the light theme"),
    ("icons-dark", "With the dark theme"),
];
/// Several files change at once.
const SETTLE: Duration = Duration::from_millis(150);
/// Of an icon in a row, and of one beside a set's name.
const LARGE: i32 = 32;
const SMALL: i32 = 24;
const SAMPLES: usize = 6;

/// The page. Keep it for as long as it's shown.
pub struct IconsPage {
    place: Place,
    toasts: Toasts,
    sets: Sets,
    shell: gio::Settings,
    /// The sets, or what is in one.
    stack: gtk::Stack,
    selects: [Select; 2],
    list: Rows<Listed>,
    inside: Inside,
    /// What a developer agent drew and isn't in a set yet.
    drafts: Rc<DraftsPart>,
    /// What was read last.
    known: RefCell<Known>,
    /// The ID of the set whose icons are shown.
    opened: RefCell<Option<String>>,
    watched: RefCell<Vec<gio::FileMonitor>>,
    /// It is read anew soon.
    soon: Cell<bool>,
    /// Counts the times it was read: only the latest is shown.
    read: Cell<u64>,
}

impl std::fmt::Debug for IconsPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IconsPage").finish_non_exhaustive()
    }
}

/// What is shown of an open set.
struct Inside {
    title: gtk::Label,
    /// What can be done with all of it.
    actions: gtk::Box,
    /// The set these are for, and whether it is in use.
    acts_on: RefCell<Option<(String, String, bool)>>,
    shipped: gtk::Box,
    in_it: Rows<Line>,
    in_it_title: gtk::Label,
    not_in_it: Rows<Line>,
    not_in_it_title: gtk::Box,
    /// Has the person's developer agent draw those.
    draws: gtk::Button,
    others: gtk::Label,
    /// What changes with a switch, by the icon's key.
    parts: RefCell<HashMap<Key, Parts>>,
}

struct Parts {
    switch: Switch,
    picture: gtk::Image,
}

#[derive(Debug, Clone, Default)]
struct Known {
    sets: Vec<Set>,
    apps: Vec<Named>,
}

/// A set as its row shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Listed {
    id: String,
    name: String,
    about: String,
    used: Option<&'static str>,
    samples: Vec<Icon>,
    dark: bool,
}

/// An app as its row in a set shows it, without whether its icon is on: that is on the switch, which keeps the keyboard.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    app: Named,
    icon: Option<Icon>,
    shipped: bool,
    dark: bool,
    /// The icon theme without a set.
    below: String,
}

impl IconsPage {
    pub fn new(toasts: &Toasts) -> Rc<IconsPage> {
        let page = gtk::Box::new(Orientation::Vertical, 12);
        page.append(&ui::muted(
            "Give your apps other icons. A set holds them, and you choose which set is in use.",
        ));
        let choice = ui::list();
        let selects = CHOSEN.map(|(_, name)| {
            let select = Select::new(name);
            choice.append(Row::new(name, "").with(select.root()).root());
            select
        });
        page.append(&choice);
        let above = choice.clone();
        page.append(&ui::heading("Sets"));
        let list = Rows::new();
        page.append(list.list());
        let new = ui::button_with_icon("lucide-plus-symbolic", "New set", Variant::Outline);
        let drawn = ui::button("Have a set drawn", Variant::Outline);
        let adds = gtk::Box::new(Orientation::Horizontal, 8);
        adds.append(&new);
        adds.append(&drawn);
        page.append(&adds);
        page.append(&ui::notice(
            "Most open apps show other icons at once, some only when they are opened again.",
            Tone::Plain,
        ));

        let stack = gtk::Stack::new();
        // As tall as what it shows.
        stack.set_vhomogeneous(false);
        stack.add_named(&page, Some("sets"));
        let (set, back, inside) = Inside::new();
        stack.add_named(&set, Some("set"));

        let place = Place::new(&stack);
        let schema = gio::SettingsSchemaSource::default().and_then(|all| all.lookup(SHELL, true));
        let keys = |s: &gio::SettingsSchema| CHOSEN.iter().all(|(key, _)| s.has_key(key));
        let ready = schema.filter(keys).and_then(|_| Sets::here());
        let missing = ready.is_none();
        let sets = ready.unwrap_or_else(|| Sets::at(PathBuf::new(), PathBuf::new()));
        // One that isn't installed would end the program; nothing is read of this one then.
        let shell = gio::Settings::new(if missing { INTERFACE } else { SHELL });
        let this = Rc::new_cyclic(|weak: &Weak<IconsPage>| {
            let (fronts, takes) = (weak.clone(), weak.clone());
            let does = Does {
                front: Box::new(move |shown| {
                    if let Some(this) = fronts.upgrade() {
                        this.show_draft(shown);
                    }
                }),
                taken: Box::new(move |set, new, themes| {
                    if let Some(this) = takes.upgrade() {
                        this.taken(set, new, themes);
                    }
                }),
            };
            let drafts = DraftsPart::new(toasts, sets.clone(), does);
            page.insert_child_after(drafts.section(), Some(&above));
            stack.add_named(drafts.page(), Some("draft"));
            IconsPage {
                place,
                toasts: toasts.clone(),
                sets,
                shell,
                stack,
                selects,
                list,
                inside,
                drafts,
                known: RefCell::default(),
                opened: RefCell::default(),
                watched: RefCell::default(),
                soon: Cell::new(false),
                read: Cell::new(0),
            }
        });
        if missing {
            let why = "The settings of skyarch's shell that choose the icons aren't installed.";
            this.place.show_missing(ICON, why);
            return this;
        }
        for ((key, _), select) in CHOSEN.iter().zip(&this.selects) {
            let shell = this.shell.clone();
            select.connect_chosen(move |id| written(shell.set_string(key, id)));
            let seen = Rc::downgrade(&this);
            this.shell.connect_changed(Some(key), move |_, _| {
                if let Some(this) = seen.upgrade() {
                    this.show();
                }
            });
        }
        this.on(&new, |this| this.ask_name(None));
        this.on(&drawn, |this| drafts::ask("", &this.toasts));
        let missing = this.inside.draws.clone();
        this.on(&missing, |this| {
            if let Some(id) = this.opened.borrow().as_deref() {
                let words = format!("draw the icons that the set {id} lacks, in its style ");
                drafts::ask(&words, &this.toasts);
            }
        });
        this.on(&back, IconsPage::back);
        let seen = Rc::downgrade(&this);
        if let Some(settings) = gtk::Settings::default()
            && settings.find_property(logo::SCHEME).is_some()
        {
            settings.connect_notify_local(Some(logo::SCHEME), move |_, _| {
                if let Some(this) = seen.upgrade() {
                    this.show();
                }
            });
        }
        // An app may have been installed meanwhile.
        let seen = Rc::downgrade(&this);
        this.root().connect_map(move |_| {
            if let Some(this) = seen.upgrade() {
                this.read();
            }
        });
        this.read();
        this
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    fn on(self: &Rc<Self>, button: &gtk::Button, act: impl Fn(&Rc<IconsPage>) + 'static) {
        let this = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                act(&this);
            }
        });
    }

    fn read(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        let sets = self.sets.clone();
        let count = self.read.get() + 1;
        self.read.set(count);
        glib::spawn_future_local(async move {
            let known = away(move || Known {
                sets: sets.all(),
                // The agents have no entry in a menu, and their logos are in the bar.
                apps: key::installed(&Apps::load(), |app| app.id.starts_with("ai.skyarch.Agent.")),
            });
            let known = known.await;
            let (Some(this), Some(known)) = (this.upgrade(), known) else {
                return;
            };
            if this.read.get() == count {
                this.watch(&known.sets);
                this.known.replace(known);
                this.show();
            }
        });
    }

    fn watch(self: &Rc<Self>, sets: &[Set]) {
        // Without it nothing tells of the first set.
        let _ = std::fs::create_dir_all(self.sets.folder());
        let folders = sets.iter().map(|set| set.folder.clone());
        let folders = [self.sets.folder().to_owned()].into_iter().chain(folders);
        let watched = folders
            .filter(|folder| folder.is_dir())
            .filter_map(|folder| {
                let monitor = gio::File::for_path(folder)
                    .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
                    .ok()?;
                let this = Rc::downgrade(self);
                monitor.connect_changed(move |_, _, _, _| {
                    if let Some(this) = this.upgrade() {
                        this.read_soon();
                    }
                });
                Some(monitor)
            });
        for old in self.watched.replace(watched.collect()) {
            old.cancel();
        }
    }

    fn read_soon(self: &Rc<Self>) {
        if self.soon.replace(true) {
            return;
        }
        let this = Rc::downgrade(self);
        glib::timeout_add_local_once(SETTLE, move || {
            if let Some(this) = this.upgrade() {
                this.soon.set(false);
                this.read();
            }
        });
    }

    /// The IDs chosen for light and for dark. One that isn't there is none.
    fn chosen(&self, sets: &[Set]) -> [String; 2] {
        CHOSEN.map(|(key, _)| {
            let id = self.shell.string(key).to_string();
            let there = sets.iter().any(|set| set.id == id);
            if there { id } else { String::new() }
        })
    }

    fn show(self: &Rc<Self>) {
        self.place.show_page();
        let known = self.known.borrow().clone();
        let dark = looks_dark();
        let chosen = self.chosen(&known.sets);
        let mut choices = vec![(String::new(), "Original icons".to_owned())];
        let sets = known.sets.iter();
        choices.extend(sets.map(|set| (set.id.clone(), set.name.clone())));
        for (select, id) in self.selects.iter().zip(&chosen) {
            select.set_choices(&choices);
            select.choose(Some(id));
        }
        let rows = known.sets.iter().map(|set| Listed {
            id: set.id.clone(),
            name: set.name.clone(),
            about: about(set),
            used: used(&set.id, &chosen),
            samples: samples(set, &known.apps),
            dark,
        });
        self.drafts.show(&known.apps, originals(&self.below()));
        self.list.list().set_visible(!known.sets.is_empty());
        self.list
            .show(rows.collect(), |set| self.listed(set).upcast());
        let opened = self.opened.borrow().clone();
        let opened = opened.and_then(|id| known.sets.iter().find(|set| set.id == id));
        match opened {
            Some(set) => {
                self.show_set(set, &known.apps, used(&set.id, &chosen).is_some());
                self.stack.set_visible_child_name("set");
            }
            None => self.back(),
        }
    }

    fn back(self: &Rc<Self>) {
        self.opened.take();
        if !self.drafts.is_open() {
            self.stack.set_visible_child_name("sets");
        }
    }

    /// Shows the draft `id`, which a developer agent has the person look at.
    pub fn open_draft(self: &Rc<Self>, id: &str) {
        self.drafts.open(id);
    }

    fn show_draft(self: &Rc<Self>, shown: bool) {
        if shown {
            self.opened.take();
        }
        self.stack
            .set_visible_child_name(if shown { "draft" } else { "sets" });
    }

    /// The person took a draft: a new set is in use from then on, with the themes that it was drawn for.
    fn taken(self: &Rc<Self>, set: &Set, new: bool, themes: Themes) {
        if new {
            for dark in themes.each() {
                written(self.shell.set_string(CHOSEN[usize::from(*dark)].0, &set.id));
            }
        }
        self.open_new(set.clone());
        self.read();
    }

    fn open(self: &Rc<Self>, id: &str) {
        self.opened.replace(Some(id.to_owned()));
        self.show();
    }

    fn listed(self: &Rc<Self>, set: &Listed) -> gtk::Button {
        let samples = gtk::Box::builder()
            .spacing(6)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        for icon in &set.samples {
            samples.append(&picture(icon, set.dark, SMALL));
        }
        let mut row = Row::new(&set.name, &set.about);
        if let Some(used) = set.used {
            row = row.with(&ui::badge(used, Tone::Good));
        }
        let (this, id) = (Rc::downgrade(self), set.id.clone());
        row.with(&samples).into_button(move |_| {
            if let Some(this) = this.upgrade() {
                this.open(&id);
            }
        })
    }

    fn show_set(self: &Rc<Self>, set: &Set, apps: &[Named], used: bool) {
        let inside = &self.inside;
        self.show_actions(set, used);
        inside.title.set_text(&set.name);
        inside.shipped.set_visible(set.shipped);
        let (dark, below) = (looks_dark(), self.below());
        let line = |app: &Named| Line {
            app: app.clone(),
            icon: set.icons.get(&app.key).map(|icon| Icon {
                on: true,
                ..icon.clone()
            }),
            shipped: set.shipped,
            dark,
            below: below.clone(),
        };
        let (with, without): (Vec<Line>, Vec<Line>) =
            apps.iter().map(line).partition(|line| line.icon.is_some());
        let known = |key: &Key| apps.iter().any(|app| app.key == *key);
        let others = set.icons.keys().filter(|key| !known(key)).count();
        inside.others.set_visible(others > 0);
        inside.others.set_text(&match others {
            1 => "One more icon in it is for an app that isn't installed here.".to_owned(),
            n => format!("{n} more icons in it are for apps that aren't installed here."),
        });
        inside.in_it.list().set_visible(!with.is_empty());
        inside.in_it_title.set_visible(!with.is_empty());
        inside.not_in_it.list().set_visible(!without.is_empty());
        inside.not_in_it_title.set_visible(!without.is_empty());
        let originals = originals(&below);
        let make = |line: &Line| self.line(line, &originals).upcast();
        inside.in_it.show(with, make);
        inside.not_in_it.show(without, make);
        let mut parts = inside.parts.borrow_mut();
        parts.retain(|key, _| set.icons.contains_key(key));
        for (key, parts) in parts.iter() {
            let on = set.icons.get(key).is_some_and(|icon| icon.on);
            parts.switch.show(on);
            parts.picture.set_opacity(if on { 1.0 } else { 0.35 });
        }
    }

    /// What can be done with the open set.
    fn show_actions(self: &Rc<Self>, set: &Set, used: bool) {
        let on = (set.id.clone(), set.name.clone(), used);
        if self.inside.acts_on.borrow().as_ref() == Some(&on) {
            return;
        }
        self.inside.acts_on.replace(Some(on));
        let actions = &self.inside.actions;
        ui::clear(actions);
        let add = |button: gtk::Button, act: fn(&Rc<IconsPage>, &Set)| {
            let set = set.clone();
            self.on(&button, move |this| act(this, &set));
            actions.append(&button);
        };
        if !used {
            let button = ui::button("Use it", Variant::Solid);
            ui::speak(&button, &format!("Use {} with both themes", set.name));
            add(button, |this, set| {
                for (key, _) in CHOSEN {
                    written(this.shell.set_string(key, &set.id));
                }
            });
        }
        if !set.shipped {
            add(ui::button("Rename…", Variant::Outline), |this, set| {
                this.ask_name(Some(set));
            });
        }
        add(ui::button("Duplicate", Variant::Outline), |this, set| {
            let set = set.clone();
            this.change(move |sets| sets.copy(&set), |this, set| this.open_new(set));
        });
        if !set.shipped {
            let button = ui::icon_button("lucide-trash-2-symbolic", "Delete this set");
            add(button, IconsPage::ask_delete);
        }
    }

    fn line(self: &Rc<Self>, line: &Line, originals: &gtk::IconTheme) -> gtk::Box {
        let app = &line.app;
        let scale = self.root().scale_factor();
        let before = gtk::Box::new(Orientation::Horizontal, 6);
        before.append(&original(app, originals, scale));
        let Some(icon) = &line.icon else {
            let choose = ui::button("Choose…", Variant::Outline);
            ui::speak(&choose, &format!("Choose an icon for {}", app.name));
            let app = app.clone();
            self.on(&choose, move |this| this.choose(&app, false));
            let row = Row::new(&line.app.name, &also(&line.app.others));
            return row.with_before(&before).with(&choose).root().clone();
        };
        let arrow = ui::icon("lucide-chevron-right-symbolic");
        arrow.set_pixel_size(14);
        arrow.add_css_class("ui-muted");
        before.append(&arrow);
        let new = picture(icon, line.dark, LARGE);
        before.append(&new);
        let change = ui::button("Change…", Variant::Outline);
        ui::speak(&change, &format!("Change the icon of {}", app.name));
        let (of, now) = (app.clone(), icon.clone());
        self.on(&change, move |this| this.ask_change(&of, &now));
        let mut row = Row::new(&app.name, &also(&app.others))
            .with_before(&before)
            .with(&change);
        if icon.is_own() {
            let out = ui::button("Take out", Variant::Ghost);
            ui::speak(&out, &format!("Take the icon of {} out", app.name));
            let of = app.clone();
            self.on(&out, move |this| this.take_out(&of, false));
            row = row.with(&out);
        }
        let (this, key) = (Rc::downgrade(self), app.key.clone());
        let switch = Switch::new(move |on| {
            let Some(this) = this.upgrade() else { return };
            let key = key.clone();
            this.change_opened(move |sets, id| sets.switch(id, &key, on));
        });
        row = row.with(switch.widget());
        let parts = Parts {
            switch,
            picture: new,
        };
        self.inside
            .parts
            .borrow_mut()
            .insert(app.key.clone(), parts);
        row.root().clone()
    }

    /// The icon theme that apps' own icons are from.
    fn below(&self) -> String {
        let before: Option<String> = self.shell.get(BEFORE);
        let schema = gio::SettingsSchemaSource::default().and_then(|s| s.lookup(INTERFACE, true));
        let now = || {
            schema.filter(|schema| schema.has_key(THEME))?;
            Some(gio::Settings::new(INTERFACE).string(THEME).to_string())
        };
        let below = before.filter(|before| !before.is_empty()).or_else(now);
        below
            .filter(|theme| !theme.is_empty() && !is_ours(theme))
            .unwrap_or_else(|| PLAIN.to_owned())
    }

    /// Does `work` with the sets, away from the main loop, and then `done` with what it gave.
    fn change<T: Send + 'static>(
        self: &Rc<Self>,
        work: impl FnOnce(&Sets) -> io::Result<T> + Send + 'static,
        done: impl FnOnce(&Rc<IconsPage>, T) + 'static,
    ) {
        let (this, sets) = (Rc::downgrade(self), self.sets.clone());
        glib::spawn_future_local(async move {
            let made = away(move || work(&sets)).await;
            let (Some(this), Some(made)) = (this.upgrade(), made) else {
                return;
            };
            match made {
                Ok(made) => done(&this, made),
                Err(why) => {
                    let words = format!("That didn't work: {why}.");
                    this.toasts.show(&words, Tone::Bad);
                }
            }
            // A switch may show what isn't so.
            this.read();
        });
    }

    fn change_opened(
        self: &Rc<Self>,
        work: impl FnOnce(&Sets, &str) -> io::Result<()> + Send + 'static,
    ) {
        let Some(id) = self.opened.borrow().clone() else {
            return;
        };
        self.change(move |sets| work(sets, &id), |_, ()| {});
    }

    fn take_out(self: &Rc<Self>, app: &Named, dark: bool) {
        let key = app.key.clone();
        self.change_opened(move |sets, id| sets.take_out(id, &key, dark));
    }

    fn open_new(self: &Rc<Self>, set: Set) {
        let id = set.id.clone();
        {
            let sets = &mut self.known.borrow_mut().sets;
            sets.retain(|other| other.id != id);
            sets.push(set);
        }
        self.open(&id);
    }

    /// Asks for the name of a new set, or another one for `set`.
    fn ask_name(self: &Rc<Self>, set: Option<&Set>) {
        let Some(parent) = window_of(self.root()) else {
            return;
        };
        let (title, yes) = match set {
            Some(_) => ("Rename this set", "Rename"),
            None => ("New set", "Create"),
        };
        let dialog = persons(Dialog::new(&parent, title, ""));
        let name = ui::input("My icons");
        name.set_max_length(60);
        name.set_activates_default(true);
        dialog.body().append(Field::new("Name", &name).root());
        dialog.add_cancel("Cancel");
        let create = dialog.add_action(yes, Variant::Solid);
        let could = create.clone();
        name.connect_changed(move |name| could.set_sensitive(!name.text().trim().is_empty()));
        name.set_text(set.map_or("", |set| &set.name));
        create.set_sensitive(set.is_some());
        let (id, window) = (set.map(|set| set.id.clone()), dialog.clone());
        let typed = name.clone();
        self.on(&create, move |this| {
            let name = typed.text().to_string();
            match id.clone() {
                Some(id) => this.change(move |sets| sets.rename(&id, &name), |_, ()| {}),
                None => this.change(move |sets| sets.create(&name), IconsPage::open_new),
            }
            window.close();
        });
        dialog.present();
        name.grab_focus();
    }

    fn ask_delete(self: &Rc<Self>, set: &Set) {
        let Some(parent) = window_of(self.root()) else {
            return;
        };
        let used = CHOSEN.map(|(key, _)| self.shell.string(key) == set.id);
        let words = match used.contains(&true) {
            true => "It goes to the trash with its icons. Your apps get their original icons back.",
            false => "It goes to the trash with its icons.",
        };
        let (this, folder) = (Rc::downgrade(self), set.folder.clone());
        let question = format!("Delete {}?", set.name);
        persons(ui::confirm(
            &parent,
            &question,
            words,
            "Delete",
            move || {
                let Some(this) = this.upgrade() else { return };
                this.change(
                    move |_| {
                        gio::File::for_path(&folder)
                            .trash(gio::Cancellable::NONE)
                            .map_err(|e| {
                                io::Error::other(e.message().trim_end_matches('.').to_owned())
                            })
                    },
                    move |this, ()| {
                        for ((key, _), used) in CHOSEN.into_iter().zip(used) {
                            if used {
                                written(this.shell.set_string(key, ""));
                            }
                        }
                        this.back();
                    },
                );
            },
        ));
    }

    /// Asks which of an icon's two pictures is to be another.
    fn ask_change(self: &Rc<Self>, app: &Named, icon: &Icon) {
        let Some(parent) = window_of(self.root()) else {
            return;
        };
        let title = format!("Icon of {}", app.name);
        let about = "Any SVG or PNG picture. One is enough for both themes.";
        let dialog = persons(Dialog::new(&parent, &title, about));
        let list = ui::list();
        for (dark, (_, name)) in [false, true].into_iter().zip(CHOSEN) {
            let shares = dark && icon.dark.is_none();
            let mut row = Row::new(name, if shares { "The same picture" } else { "" })
                .with_before(&picture(icon, dark, LARGE));
            if dark && icon.dark.as_ref().is_some_and(|shot| shot.own) {
                let same = ui::button("Take out", Variant::Ghost);
                ui::speak(&same, "Take out the picture for the dark theme");
                let (app, window) = (app.clone(), dialog.clone());
                self.on(&same, move |this| {
                    window.close();
                    this.take_out(&app, true);
                });
                row = row.with(&same);
            }
            let choose = ui::button("Choose…", Variant::Outline);
            ui::speak(&choose, &format!("Choose a picture: {name}"));
            let (app, window) = (app.clone(), dialog.clone());
            self.on(&choose, move |this| {
                window.close();
                this.choose(&app, dark);
            });
            list.append(row.with(&choose).root());
        }
        dialog.body().append(&list);
        let anew = ui::button("Have it drawn…", Variant::Outline);
        ui::speak(&anew, &format!("Have the icon of {} drawn anew", app.name));
        anew.set_halign(Align::Start);
        let (of, window) = (app.clone(), dialog.clone());
        self.on(&anew, move |this| {
            let Some(id) = this.opened.borrow().clone() else {
                return;
            };
            window.close();
            let words = drafts::anew(&of.name, of.key.as_str(), &format!("set {id}"));
            drafts::ask(&words, &this.toasts);
        });
        dialog.body().append(&anew);
        dialog.add_cancel("Close");
        dialog.present();
    }

    /// Has the person choose a file for an app's icon, for the dark theme alone if `dark`.
    fn choose(self: &Rc<Self>, app: &Named, dark: bool) {
        let Some(id) = self.opened.borrow().clone() else {
            return;
        };
        let dialog = gtk::FileDialog::new();
        dialog.set_title(&format!("Icon for {}", app.name));
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("SVG and PNG pictures"));
        filter.add_mime_type("image/svg+xml");
        filter.add_mime_type("image/png");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        dialog.set_filters(Some(&filters));
        let (this, key) = (Rc::downgrade(self), app.key.clone());
        let window = window_of(self.root());
        dialog.open(window.as_ref(), gio::Cancellable::NONE, move |chosen| {
            let path = chosen.ok().and_then(|file| file.path());
            if let (Some(this), Some(path)) = (this.upgrade(), path) {
                this.put(id, key, dark, path);
            }
        });
    }

    fn put(self: &Rc<Self>, id: String, key: Key, dark: bool, path: PathBuf) {
        self.change(
            move |sets| match Picture::from_file(&path) {
                Ok(picture) => sets.put(&id, &key, dark, &picture).map(|()| None),
                Err(why) => Ok(Some(why.to_string())),
            },
            |this, refused| {
                if let Some(why) = refused {
                    this.toasts.show(&why, Tone::Warning);
                }
            },
        );
    }
}

impl Inside {
    /// It, the button that leads back, and its parts.
    fn new() -> (gtk::Box, gtk::Button, Inside) {
        let page = gtk::Box::new(Orientation::Vertical, 12);
        let back = ui::button_with_icon("lucide-arrow-left-symbolic", "All sets", Variant::Ghost);
        back.set_halign(Align::Start);
        page.append(&back);
        let title = ui::title("");
        title.set_hexpand(true);
        let actions = gtk::Box::new(Orientation::Horizontal, 8);
        page.append(&ui::fold(&title, &actions));
        let shipped = ui::notice(
            "This set comes with skyarch, and gets new icons with its updates. What you change here is kept.",
            Tone::Plain,
        );
        page.append(&shipped);
        let in_it_title = ui::heading("In this set");
        page.append(&in_it_title);
        let in_it = Rows::new();
        page.append(in_it.list());
        let others = ui::muted("");
        page.append(&others);
        let heading = ui::heading("Not in this set yet");
        heading.set_hexpand(true);
        let draws = ui::button("Draw the missing ones", Variant::Outline);
        let not_in_it_title = ui::fold(&heading, &draws);
        page.append(&not_in_it_title);
        let not_in_it = Rows::new();
        page.append(not_in_it.list());
        let inside = Inside {
            title,
            actions,
            acts_on: RefCell::default(),
            shipped,
            in_it,
            in_it_title,
            not_in_it,
            not_in_it_title,
            draws,
            others,
            parts: RefCell::default(),
        };
        (page, back, inside)
    }
}

fn written(done: Result<(), glib::BoolError>) {
    if let Err(e) = done {
        eprintln!("skyarch-settings: {e}");
    }
}

/// Icons as they are in the theme `below`, whatever set is in use.
fn originals(below: &str) -> gtk::IconTheme {
    let theme = gtk::IconTheme::new();
    theme.set_theme_name(Some(below));
    // The agents' icons, ours and the person's.
    theme.add_resource_path("/ai/skyarch/Ui/icons");
    theme.add_search_path(logo::own_pictures());
    theme
}

/// A picture that says nothing to a screen reader: the row has the app's name.
pub(crate) fn quiet(size: i32) -> gtk::Image {
    glib::Object::builder()
        .property("accessible-role", gtk::AccessibleRole::Presentation)
        .property("pixel-size", size)
        .build()
}

pub(crate) fn from_file(path: &Path, scale: i32) -> gtk::IconPaintable {
    gtk::IconPaintable::for_file(&gio::File::for_path(path), LARGE, scale)
}

fn picture(icon: &Icon, dark: bool, size: i32) -> gtk::Image {
    let image = quiet(size);
    if let Some(shot) = icon.picture(dark) {
        // Sharp also on a screen that shows two pixels for one.
        image.set_paintable(Some(&from_file(&shot.path, 2)));
    }
    image
}

/// The icon that an app has without a set.
pub(crate) fn original(app: &Named, theme: &gtk::IconTheme, scale: i32) -> gtk::Image {
    let image = quiet(LARGE);
    let name = match app.icon.as_deref() {
        Some(path) if path.starts_with('/') => {
            image.set_paintable(Some(&from_file(Path::new(path), scale)));
            return image;
        }
        // Asked for both at once, GTK takes the stand-in of one theme before the icon of the next.
        Some(name) => match logo::in_place_of(name) {
            Some(agents) => agents,
            None if theme.has_icon(name) => name.to_owned(),
            None => FALLBACK.to_owned(),
        },
        None => FALLBACK.to_owned(),
    };
    let found = theme.lookup_icon(
        &name,
        &[],
        LARGE,
        scale,
        gtk::TextDirection::None,
        gtk::IconLookupFlags::empty(),
    );
    image.set_paintable(Some(&found));
    image
}

/// How much is in a set.
fn about(set: &Set) -> String {
    let count = match set.icons.len() {
        0 => "No icons yet".to_owned(),
        1 => "1 icon".to_owned(),
        n => format!("{n} icons"),
    };
    let off = set.icons.values().filter(|icon| !icon.on).count();
    let mut parts = vec![count];
    if off > 0 {
        parts.push(format!("{off} off"));
    }
    if set.shipped {
        parts.push("comes with skyarch".to_owned());
    }
    parts.join(" · ")
}

/// With which theme a set is in use; `chosen` for light and for dark.
fn used(id: &str, chosen: &[String; 2]) -> Option<&'static str> {
    match chosen.each_ref().map(|chosen| chosen == id) {
        [true, true] => Some("In use"),
        [true, false] => Some("In use when light"),
        [false, true] => Some("In use when dark"),
        [false, false] => None,
    }
}

/// Some of its icons, first those of apps that are here.
fn samples(set: &Set, apps: &[Named]) -> Vec<Icon> {
    let here = |key: &Key| apps.iter().any(|app| app.key == *key);
    let (mut first, then): (Vec<_>, Vec<_>) = set.used().partition(|(key, _)| here(key));
    first.extend(then);
    let first = first.into_iter().take(SAMPLES);
    first.map(|(_, icon)| icon.clone()).collect()
}

/// Which other apps have the same icon.
fn also(others: &[String]) -> String {
    match others {
        [] => String::new(),
        [one] => format!("Also for {one}"),
        [one, two] => format!("Also for {one} and {two}"),
        [one, rest @ ..] => format!("Also for {one} and {} others", rest.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_says_where_it_is_in_use() {
        let chosen = |light: &str, dark: &str| [light.to_owned(), dark.to_owned()];
        assert_eq!(used("a", &chosen("a", "a")), Some("In use"));
        assert_eq!(used("a", &chosen("a", "")), Some("In use when light"));
        assert_eq!(used("a", &chosen("b", "a")), Some("In use when dark"));
        assert_eq!(used("a", &chosen("", "b")), None);
    }

    #[test]
    fn a_row_says_whose_the_icon_is_too() {
        let names = |all: &[&str]| -> Vec<String> { all.iter().map(|s| (*s).to_owned()).collect() };
        assert_eq!(also(&[]), "");
        assert_eq!(also(&names(&["A"])), "Also for A");
        assert_eq!(also(&names(&["A", "B"])), "Also for A and B");
        assert_eq!(also(&names(&["A", "B", "C"])), "Also for A and 2 others");
    }

    #[test]
    fn a_set_says_how_much_is_in_it() {
        let shipped = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/icon-sets");
        let sets = Sets::at("/nowhere".into(), shipped.into());
        let mut glass = sets.find(skyarch_icons::GLASS).unwrap();
        assert_eq!(about(&glass), "11 icons · comes with skyarch");
        let firefox = Key::new("firefox").unwrap();
        let here = Named {
            key: firefox.clone(),
            name: "Firefox".into(),
            others: Vec::new(),
            icon: None,
        };
        let first = samples(&glass, &[here]);
        assert_eq!((first.len(), &first[0]), (SAMPLES, &glass.icons[&firefox]));
        glass.icons.get_mut(&firefox).unwrap().on = false;
        glass.shipped = false;
        assert_eq!(about(&glass), "11 icons · 1 off");
        glass.icons.clear();
        assert_eq!(about(&glass), "No icons yet");
    }
}
