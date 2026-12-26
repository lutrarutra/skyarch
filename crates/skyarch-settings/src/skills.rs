//! The skills: instructions that the agents follow. A tab for each kind, which is who uses them; in it which are on,
//! what each may do, and adding and deleting the person's own.
//!
//! What there is comes from their files, read anew when these change; skyarch's daemon turns them on and off.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Orientation, gio, glib};
use skyarch_skills::edit::{between, forget, write};
use skyarch_skills::{Listed, Origin, SkillKind, Status, developer};
use skyarch_system::skills::Instructions;
use skyarch_system::{Error, skills};
use skyarch_ui::{self as ui, Row, Toasts, Tone, Variant};

use crate::editor::{Save, Text, editor};
use crate::pieces::{Place, Rows, Switch, asks_shell, away, persons, tried, window_of};

fn icon(kind: SkillKind) -> &'static str {
    match kind {
        SkillKind::System => "lucide-monitor-symbolic",
        SkillKind::Developer => "lucide-code-symbolic",
        SkillKind::Workflow => "lucide-zap-symbolic",
    }
}

/// Several files change at once when a skill is saved.
const SETTLE: Duration = Duration::from_millis(150);

/// The two that the page is by turns.
const TABS: &str = "tabs";
const EDITOR: &str = "editor";
/// Said where the original of what the person changed has changed since.
const BEHIND: &str = "The original has changed since you made your version. Edit shows how.";

/// Has the shell show its card for a developer agent that writes one, of the kind that goes with it.
const WRITE: &str = "write-skill";

/// Who uses those of the kind `kind`.
fn about(kind: SkillKind) -> &'static str {
    match kind {
        SkillKind::System => {
            "For the system agent, the one you ask from the overlay. It follows a skill by itself when what you ask fits."
        }
        SkillKind::Developer => {
            "For the developer agents that you start with <> in the overlay. Each gets those that are on. Only one that may \
             use the desktop gets the system skills too."
        }
        SkillKind::Workflow => {
            "Started by you, with / and its name where you ask, or at a time. No agent starts one by itself."
        }
    }
}

/// What one would be good for, where there is none.
fn good_for(kind: SkillKind) -> &'static str {
    match kind {
        SkillKind::System => {
            "None yet. One could say how you like your windows laid out, or how an app of yours works."
        }
        SkillKind::Developer => {
            "None yet. One could say how you want code reviewed, or bring the program that publishes your site."
        }
        SkillKind::Workflow => {
            "None yet. One could be /weekly-report: gather what you did and write the mail about it."
        }
    }
}

/// What else is to be known of them.
fn notes(kind: SkillKind) -> &'static [&'static str] {
    match kind {
        SkillKind::System => &[
            "The system agent remembers one for you: when it has done something as you like it, say “remember how I do this”.",
        ],
        SkillKind::Developer => &[
            "What you turn on or off counts from the next start of a developer agent.",
            "Codex, Pi and OpenCode also have them when you start them in a terminal of your own: skyarch links those that \
             are on in ~/.agents/skills. Claude Code and Antigravity get them only when you start them here.",
        ],
        SkillKind::Workflow => &[],
    }
}

/// What a tab has to show those of its kind.
struct Tab {
    kind: SkillKind,
    empty: gtk::Box,
    /// Without whether they are on: that is on the switches, which keep the keyboard so.
    rows: Rows<Listed>,
}

/// The page. Keep it for as long as it's shown.
pub struct SkillsPage {
    /// The tabs, or the text that is being changed.
    root: gtk::Stack,
    place: Place,
    toasts: Toasts,
    /// What the system agent is told, over its skills.
    told: gtk::Box,
    tabs: [Tab; 3],
    /// Kept for as long as its stack is.
    _bar: Rc<ui::Tabs>,
    /// By the skill's ID.
    switches: RefCell<HashMap<String, Switch>>,
    /// Tells when their files change.
    watched: RefCell<Vec<gio::FileMonitor>>,
    /// They are read anew soon.
    soon: Cell<bool>,
}

impl std::fmt::Debug for SkillsPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SkillsPage").finish_non_exhaustive()
    }
}

impl SkillsPage {
    pub fn new(toasts: &Toasts) -> Rc<SkillsPage> {
        let page = gtk::Box::new(Orientation::Vertical, 12);
        let stack = gtk::Stack::new();
        stack.set_vhomogeneous(false);
        let bar = ui::Tabs::new(&stack, "Kinds of skills");
        let mut buttons = Vec::new();
        let told = gtk::Box::new(Orientation::Vertical, 0);
        let tabs = SkillKind::ALL.map(|kind| {
            let body = gtk::Box::new(Orientation::Vertical, 12);
            if kind == SkillKind::System {
                body.append(&told);
            }
            body.append(&ui::muted(about(kind)));
            let empty = ui::nothing(icon(kind), good_for(kind));
            body.append(&empty);
            let rows = Rows::new();
            body.append(rows.list());
            let adds = gtk::Box::new(Orientation::Horizontal, 8);
            let new = ui::button_with_icon("lucide-plus-symbolic", "New", Variant::Solid);
            let one = kind.title().to_lowercase();
            ui::speak(&new, &format!("Have a developer agent write a {one}"));
            let folder = ui::button("Add from a folder", Variant::Outline);
            ui::speak(&folder, &format!("Add a {one} from its folder"));
            let file = ui::button("Add a file", Variant::Outline);
            ui::speak(&file, &format!("Add a {one} from a file"));
            for button in [&new, &folder, &file] {
                adds.append(button);
            }
            body.append(&adds);
            for note in notes(kind) {
                body.append(&ui::notice(note, Tone::Plain));
            }
            bar.add(&kind.to_string(), kind.tab(), Some(icon(kind)), &body);
            buttons.push((kind, new, folder, file));
            Tab { kind, empty, rows }
        });
        page.append(bar.root());
        page.append(&stack);
        page.append(&ui::notice(
            "One that you add is a folder with a SKILL.md, or that file alone. If it has programs of its own, turn it on \
             once you have seen what they do.",
            Tone::Plain,
        ));
        let place = Place::new(&page);
        let root = gtk::Stack::new();
        root.set_vhomogeneous(false);
        root.add_named(place.root(), Some(TABS));
        let this = Rc::new(SkillsPage {
            root,
            place,
            told,
            toasts: toasts.clone(),
            tabs,
            _bar: bar,
            switches: RefCell::default(),
            watched: RefCell::default(),
            soon: Cell::new(false),
        });
        for (kind, new, folder, file) in buttons {
            let toasts = toasts.clone();
            new.connect_clicked(move |_| asks_shell(WRITE, Some(kind.to_string()), &toasts));
            for (button, whole) in [(folder, true), (file, false)] {
                let this = Rc::downgrade(&this);
                button.connect_clicked(move |_| {
                    if let Some(this) = this.upgrade() {
                        this.choose(kind, whole);
                    }
                });
            }
        }
        this.read();
        this
    }

    pub fn root(&self) -> &gtk::Widget {
        self.root.upcast_ref()
    }

    /// Reads the skills anew, and watches the files of those there are.
    fn read(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let read = away(|| (skyarch_skills::list(), skills::instructions().ok())).await;
            if let (Some(this), Some((listed, told))) = (this.upgrade(), read) {
                this.watch(&listed);
                this.show(listed);
                this.show_told(told);
            }
        });
    }

    fn watch(self: &Rc<Self>, listed: &[Listed]) {
        let folders = skyarch_skills::roots().into_iter().map(|root| root.path);
        let folders = folders.chain(skyarch_skills::config_dir());
        let folders = folders.chain(listed.iter().map(|skill| skill.dir.clone()));
        let watched = folders.filter_map(|folder| {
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
        let watched = watched.collect();
        for old in self.watched.replace(watched) {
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

    fn show(self: &Rc<Self>, listed: Vec<Listed>) {
        self.place.show_page();
        let shown = listed.iter().map(|skill| Listed {
            status: match skill.status {
                Status::On => Status::Off,
                status => status,
            },
            ..skill.clone()
        });
        let shown: Vec<Listed> = shown.collect();
        for tab in &self.tabs {
            let its = shown.iter().filter(|skill| skill.kind == tab.kind);
            let its: Vec<Listed> = its.cloned().collect();
            tab.empty.set_visible(its.is_empty());
            tab.rows.list().set_visible(!its.is_empty());
            tab.rows.show(its, |skill| self.row(skill).upcast());
        }
        let mut switches = self.switches.borrow_mut();
        switches.retain(|id, _| listed.iter().any(|skill| skill.id == *id));
        for skill in &listed {
            if let Some(switch) = switches.get(&skill.id) {
                switch.show(skill.is_on());
            }
        }
    }

    /// The row of what the system agent is told. None: skyarch's daemon, which knows, doesn't answer.
    fn show_told(self: &Rc<Self>, told: Option<Instructions>) {
        ui::clear(&self.told);
        let Some(told) = told else { return };
        let about = "What the system agent is told about how to work, whichever program it is.";
        let button = ui::button("Edit", Variant::Outline);
        ui::dress(&button, Variant::Outline, ui::Size::Small);
        button.set_valign(gtk::Align::Center);
        ui::speak(&button, "Edit the instructions");
        let whose = match told.from {
            Some(_) => "Changed by you",
            None => "From skyarch",
        };
        let mut row = Row::new("Instructions", about)
            .with_icon("lucide-bot-symbolic")
            .with(&button);
        let text = instructions(&told);
        if !(text.new.is_empty() && text.gone.is_empty()) {
            row = row.under(&under_name(ui::notice(BEHIND, Tone::Warning)));
        }
        let row = row.under(&under_name(ui::detail(whose)));
        let this = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                let save =
                    |text: String| skills::set_instructions(&text).map_err(|e| e.to_string());
                this.edit(&text, Arc::new(save));
            }
        });
        let list = Rows::<()>::new();
        list.show(vec![()], |()| row.root().clone().upcast());
        self.told.append(list.list());
    }

    /// Has `text` changed in the page's place.
    fn edit(self: &Rc<Self>, text: &Text, save: Save) {
        let this = Rc::downgrade(self);
        let editor = editor(text, save, move || {
            let Some(this) = this.upgrade() else { return };
            this.root.set_visible_child_name(TABS);
            if let Some(editor) = this.root.child_by_name(EDITOR) {
                // Not within its own button's signal.
                let root = this.root.clone();
                glib::idle_add_local_once(move || root.remove(&editor));
            }
            this.read();
        });
        if let Some(before) = self.root.child_by_name(EDITOR) {
            self.root.remove(&before);
        }
        self.root.add_named(&editor, Some(EDITOR));
        self.root.set_visible_child_name(EDITOR);
    }

    fn row(self: &Rc<Self>, skill: &Listed) -> gtk::Box {
        let name = &skill.name;
        let act = |icon: &str, spoken: &str, act: fn(&Rc<SkillsPage>, &Listed)| {
            let button = ui::icon_button(icon, spoken);
            let (this, skill) = (Rc::downgrade(self), skill.clone());
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    act(&this, &skill);
                }
            });
            button
        };
        let mut row = Row::new(name, &skill.description)
            .with_icon(icon(skill.kind))
            .with(&self.editor(skill));
        if skill.origin == Origin::User && skill.changed.is_none() {
            row = row.with(&act(
                "lucide-trash-2-symbolic",
                &format!("Delete {name}"),
                SkillsPage::ask_delete,
            ));
        }
        if skill.problem.is_none() {
            let (this, id) = (Rc::downgrade(self), skill.id.clone());
            let switch = Switch::new(move |on| {
                if let Some(this) = this.upgrade() {
                    this.turn(&id, on);
                }
            });
            row = row.with(switch.widget());
            self.switches.borrow_mut().insert(skill.id.clone(), switch);
        }
        for (words, tone) in warnings(skill) {
            row = row.under(&under_name(ui::notice(&words, tone)));
        }
        let more = gtk::Box::new(Orientation::Vertical, 4);
        for line in facts(skill) {
            more.append(&ui::detail(&line));
        }
        row.under(&under_name(more)).root().clone()
    }

    /// The button for all that changes it: by hand, with a developer agent, and what kind it is.
    fn editor(self: &Rc<Self>, skill: &Listed) -> gtk::MenuButton {
        type Act = Box<dyn Fn(&Rc<SkillsPage>, &Listed)>;
        let mut choices: Vec<(&str, String, Act)> = vec![(
            "lucide-file-text-symbolic",
            "Change the text".into(),
            Box::new(|this, skill| this.change(skill)),
        )];
        choices.push((
            "lucide-folder-open-symbolic",
            "Show its files".into(),
            Box::new(|this, skill| this.show_files(skill)),
        ));
        if skill.changed.is_some() {
            choices.push((
                "lucide-rotate-cw-symbolic",
                "Back to the original".into(),
                Box::new(|this, skill| this.ask_original(skill)),
            ));
        }
        if skill.problem.is_none() {
            choices.insert(
                1,
                (
                    "lucide-code-symbolic",
                    "Change with a developer agent".into(),
                    Box::new(|this, skill| {
                        let which = format!("{}/{}", skill.kind, skill.id);
                        asks_shell(WRITE, Some(which), &this.toasts);
                    }),
                ),
            );
        }
        if skill.problem.is_none() && skill.origin == Origin::User && skill.changed.is_none() {
            for kind in SkillKind::ALL
                .into_iter()
                .filter(|kind| *kind != skill.kind)
            {
                choices.push((
                    icon(kind),
                    format!("Make it a {}", kind.title().to_lowercase()),
                    Box::new(move |this, skill| this.make(skill, kind)),
                ));
            }
        }
        let list = gtk::Box::new(Orientation::Vertical, 2);
        let popover = gtk::Popover::new();
        popover.set_child(Some(&list));
        for (image, words, act) in choices {
            let choice = ui::button_with_icon(image, &words, Variant::Ghost);
            if let Some(inside) = choice.child() {
                inside.set_halign(gtk::Align::Start);
            }
            let (this, skill, menu) = (Rc::downgrade(self), skill.clone(), popover.downgrade());
            choice.connect_clicked(move |_| {
                if let Some(menu) = menu.upgrade() {
                    menu.popdown();
                }
                if let Some(this) = this.upgrade() {
                    act(&this, &skill);
                }
            });
            list.append(&choice);
        }
        let button = gtk::MenuButton::new();
        button.set_label("Edit");
        button.set_popover(Some(&popover));
        ui::dress(&button, Variant::Outline, ui::Size::Small);
        button.set_valign(gtk::Align::Center);
        ui::speak(&button, &format!("Edit {}", skill.name));
        button
    }

    /// Makes it one of the kind `kind`.
    fn make(self: &Rc<Self>, skill: &Listed, kind: SkillKind) {
        let (this, skill) = (Rc::downgrade(self), skill.clone());
        let done = tried(self.toasts.clone(), move || moved(&skill, kind));
        glib::spawn_future_local(async move {
            done.await;
            if let Some(this) = this.upgrade() {
                this.read();
            }
        });
    }

    fn turn(self: &Rc<Self>, id: &str, on: bool) {
        let id = id.to_owned();
        let done = tried(self.toasts.clone(), move || skills::turn(&id, on));
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            done.await;
            // If that didn't work, its switch shows what isn't so.
            if let Some(this) = this.upgrade() {
                this.read();
            }
        });
    }

    /// Has the person change its text. One of a package becomes theirs once they save.
    fn change(self: &Rc<Self>, skill: &Listed) {
        let (this, skill) = (Rc::downgrade(self), skill.clone());
        glib::spawn_future_local(async move {
            let file = skill.file();
            let read = away(move || std::fs::read_to_string(file)).await;
            let (Some(this), Some(read)) = (this.upgrade(), read) else {
                return;
            };
            match read {
                Ok(text) => {
                    let of = text_of(&skill, text);
                    this.edit(&of, Arc::new(move |text| written(&skill, &text)));
                }
                Err(e) => this
                    .toasts
                    .show(&format!("It can't be read: {e}."), Tone::Bad),
            }
        });
    }

    fn show_files(self: &Rc<Self>, skill: &Listed) {
        let file = gio::File::for_path(skill.file());
        let toasts = self.toasts.clone();
        gtk::FileLauncher::new(Some(&file)).open_containing_folder(
            window_of(self.place.root()).as_ref(),
            gio::Cancellable::NONE,
            move |shown| {
                if let Err(error) = shown {
                    toasts.show(error.message(), Tone::Bad);
                }
            },
        );
    }

    fn ask_original(self: &Rc<Self>, skill: &Listed) {
        let Some(parent) = window_of(self.place.root()) else {
            return;
        };
        let (this, of) = (Rc::downgrade(self), skill.clone());
        persons(ui::confirm(
            &parent,
            &format!("Back to the original of {}?", skill.name),
            "Your version goes to the trash with all its files.",
            "Back to the original",
            move || {
                let Some(this) = this.upgrade() else { return };
                let done = tried(this.toasts.clone(), move || original(&of));
                glib::spawn_future_local(async move {
                    done.await;
                    this.read();
                });
            },
        ));
    }

    fn ask_delete(self: &Rc<Self>, skill: &Listed) {
        let Some(parent) = window_of(self.place.root()) else {
            return;
        };
        let (this, of) = (Rc::downgrade(self), skill.clone());
        persons(ui::confirm(
            &parent,
            &format!("Delete {}?", skill.name),
            "It goes to the trash with all its files.",
            "Delete",
            move || {
                let Some(this) = this.upgrade() else { return };
                let done = tried(this.toasts.clone(), move || delete(&of));
                glib::spawn_future_local(async move {
                    done.await;
                    this.read();
                });
            },
        ));
    }

    /// Has the person choose the skill to add: a folder, `whole`, or a file.
    fn choose(self: &Rc<Self>, kind: SkillKind, whole: bool) {
        let dialog = gtk::FileDialog::new();
        dialog.set_title(&format!("Add a {}", kind.title().to_lowercase()));
        let this = Rc::downgrade(self);
        let chosen = move |chosen: Result<gio::File, glib::Error>| {
            let path = chosen.ok().and_then(|file| file.path());
            if let (Some(this), Some(path)) = (this.upgrade(), path) {
                this.add(kind, path);
            }
        };
        let window = window_of(self.place.root());
        if whole {
            dialog.select_folder(window.as_ref(), gio::Cancellable::NONE, chosen);
            return;
        }
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Skills"));
        filter.add_pattern("*.md");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        dialog.set_filters(Some(&filters));
        dialog.open(window.as_ref(), gio::Cancellable::NONE, chosen);
    }

    fn add(self: &Rc<Self>, kind: SkillKind, from: PathBuf) {
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let added = away(move || add(kind, &from)).await;
            let (Some(this), Some(added)) = (this.upgrade(), added) else {
                return;
            };
            match added {
                Ok(words) => this.toasts.show(&words, Tone::Good),
                Err(why) => this.toasts.show(&why, Tone::Bad),
            }
            this.read();
        });
    }
}

/// `widget` as far in as a row's words, which stand beside its icon.
fn under_name<W: IsA<gtk::Widget>>(widget: W) -> W {
    widget.set_margin_start(30);
    widget
}

/// What is wrong with it, or to know before it's turned on again.
fn warnings(skill: &Listed) -> Vec<(String, Tone)> {
    let mut warnings = Vec::new();
    if let Some(problem) = &skill.problem {
        warnings.push((format!("It can't be used: {problem}"), Tone::Bad));
    } else if skill.status == Status::Changed {
        warnings.push((
            "It changed since you turned it on, so it is off until you turn it on again.".into(),
            Tone::Warning,
        ));
    }
    if skill.changed.as_ref().is_some_and(|changed| changed.behind) {
        warnings.push((BEHIND.into(), Tone::Warning));
    }
    if let Some(why) = &skill.unlinked {
        warnings.push((why.clone(), Tone::Warning));
    }
    if skill.kind == SkillKind::Developer && !skill.is_on() && developer::is_in_use(&skill.id) {
        warnings.push((
            "A developer agent that is still running was started with it, and has it until it ends."
                .into(),
            Tone::Plain,
        ));
    }
    warnings
}

/// When it is used and where it is from, and what it may do: a line each.
fn facts(skill: &Listed) -> Vec<String> {
    let said = |phrases: &[String]| {
        let quoted: Vec<String> = phrases.iter().map(|said| format!("“{said}”")).collect();
        quoted.join(" or ")
    };
    let from = match skill.changed {
        Some(_) => "Changed by you",
        None => skill.from(),
    };
    let mut lines = vec![match skill.kind {
        SkillKind::Workflow => format!("/{} · {}", skill.id, from),
        SkillKind::System if !skill.triggers.is_empty() => {
            let phrases = said(&skill.triggers);
            format!("When you say {phrases} · {}", from)
        }
        SkillKind::System | SkillKind::Developer => from.to_owned(),
    }];
    if let Some(schedule) = &skill.schedule {
        lines.push(format!("Runs by itself while it is on: {schedule}"));
    }
    lines.extend(skill.tools.iter().map(|tool| format!("Tool {tool}.")));
    if !skill.programs.is_empty() {
        lines.push(format!("{}.", skyarch_skills::runs(&skill.programs)));
    }
    lines
}

/// Copies the skill at `from` to the person's of the kind `kind`, and turns it on if it is words alone. What became of it.
fn add(kind: SkillKind, from: &std::path::Path) -> Result<String, String> {
    let root = skyarch_skills::user_dir(kind).ok_or("There is no home folder.")?;
    let skill = skyarch_skills::add(kind, &root, from)
        .map_err(|why| format!("It can't be added: {}.", why.0.trim_end_matches('.')))?;
    let name = &skill.header.name;
    if !skill.header.tools.is_empty() || !skill.programs().is_empty() {
        return Ok(format!(
            "{name} is added. Look at what its programs may do, then turn it on."
        ));
    }
    match skills::turn(&skill.id, true) {
        Ok(()) => Ok(match kind {
            SkillKind::Workflow => format!("{name} is added and on. Call it with /{}.", skill.id),
            SkillKind::System | SkillKind::Developer => format!("{name} is added and on."),
        }),
        Err(why) => Err(format!("{name} is added, but still off. {why}")),
    }
}

/// Makes it one of the kind `to`. To the developer skills and from them it is turned off, as its programs run under other
/// rules there.
fn moved(skill: &Listed, to: SkillKind) -> Result<(), Error> {
    let others = [skill.kind, to].contains(&SkillKind::Developer);
    if others && skill.status != Status::Off {
        skills::turn(&skill.id, false)?;
    }
    skyarch_skills::become_kind(&skill.id, to).map_err(|why| {
        Error::Failed(format!(
            "It can't be a {}: {}.",
            to.title().to_lowercase(),
            why.0
        ))
    })
}

/// What the editor shows of the instructions.
fn instructions(told: &Instructions) -> Text {
    let (new, gone) = told
        .from
        .as_deref()
        .map_or_else(Default::default, |from| between(from, &told.original));
    Text {
        title: "Instructions".into(),
        about: "What the system agent is told with every request, whichever program it is. What it may do by itself and what \
                you are asked about doesn't depend on this. A change counts from your next request; empty is the original."
            .into(),
        text: told.text.clone(),
        original: told.from.is_some().then(|| told.original.clone()),
        new,
        gone,
    }
}

/// What the editor shows of `skill`, whose file says `text`.
fn text_of(skill: &Listed, text: String) -> Text {
    let changed = skill.changed.clone();
    let about = match skill.origin {
        Origin::User => "",
        Origin::System => "Saving makes this your own version, which updates leave alone. ",
    };
    let counts = match skill.kind {
        SkillKind::Developer => "A change counts from the next start of a developer agent.",
        SkillKind::System | SkillKind::Workflow => "A change counts from your next request.",
    };
    Text {
        title: skill.name.clone(),
        about: format!("{about}{counts}"),
        text,
        original: changed.as_ref().map(|changed| changed.original.clone()),
        new: changed
            .as_ref()
            .map(|changed| changed.new.clone())
            .unwrap_or_default(),
        gone: changed.map(|changed| changed.gone).unwrap_or_default(),
    }
}

/// Writes `text` as `skill`'s, which stays on if it was: the person wrote it. One with tools is asked about on the card.
fn written(skill: &Listed, text: &str) -> Result<(), String> {
    write(skill.kind, &skill.id, text)
        .map_err(|why| format!("It can't be saved: {}.", why.0.trim_end_matches('.')))?;
    if !skill.is_on() {
        return Ok(());
    }
    // That it stays off its row says, with why.
    if let Err(why) = skills::turn(&skill.id, true) {
        eprintln!("skyarch-settings: {} is saved, but off: {why}", skill.id);
    }
    Ok(())
}

/// Takes the person's version away, so that the package's counts again; that is on if theirs was.
fn original(skill: &Listed) -> Result<(), Error> {
    let on = skill.is_on();
    delete(skill)?;
    if on {
        skills::turn(&skill.id, true)?;
    }
    Ok(())
}

/// Turns it off, and with that its schedule, and puts it in the trash.
fn delete(skill: &Listed) -> Result<(), Error> {
    if skill.status != Status::Off {
        skills::turn(&skill.id, false)?;
    }
    gio::File::for_path(&skill.dir)
        .trash(gio::Cancellable::NONE)
        .map_err(|error| Error::Failed(format!("It wasn't deleted: {}.", error.message())))?;
    forget(&skill.id).map_err(|e| Error::Failed(format!("It is deleted, but {e}.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill() -> Listed {
        Listed {
            id: "mail".into(),
            name: "Mail".into(),
            description: "d".into(),
            triggers: Vec::new(),
            kind: SkillKind::Workflow,
            origin: Origin::User,
            dir: "/nowhere".into(),
            status: Status::On,
            tools: Vec::new(),
            programs: Vec::new(),
            schedule: None,
            problem: None,
            unlinked: None,
            changed: None,
        }
    }

    #[test]
    fn a_row_says_how_it_is_called_and_what_it_may_do() {
        let mut skill = skill();
        assert_eq!(facts(&skill), ["/mail · Yours"]);
        skill.schedule = Some("Mon..Fri 08:00".into());
        skill.tools = vec!["unread: The mail. It runs x".into()];
        let lines = facts(&skill);
        assert_eq!(lines[1], "Runs by itself while it is on: Mon..Fri 08:00");
        assert_eq!(lines[2], "Tool unread: The mail. It runs x.");
        skill.kind = SkillKind::System;
        skill.triggers = vec!["my mail".into(), "the post".into()];
        assert_eq!(
            facts(&skill)[0],
            "When you say “my mail” or “the post” · Yours"
        );
        skill.kind = SkillKind::Developer;
        skill.programs = vec!["scripts/check.sh".into()];
        let lines = facts(&skill);
        assert_eq!(lines[0], "Yours", "its name is nothing to type");
        assert!(lines.last().unwrap().ends_with("rules: scripts/check.sh."));
    }

    #[test]
    fn a_row_warns_of_a_change_and_of_a_fault() {
        let mut skill = skill();
        assert!(warnings(&skill).is_empty());
        skill.status = Status::Changed;
        assert_eq!(warnings(&skill)[0].1, Tone::Warning);
        skill.problem = Some("no name".into());
        let told = warnings(&skill);
        assert_eq!(told, [("It can't be used: no name".into(), Tone::Bad)]);
    }

    #[test]
    fn a_change_of_the_persons_stays_and_a_later_one_of_the_original_is_shown() {
        let mut skill = skill();
        skill.changed = Some(skyarch_skills::edit::Changed {
            original: "1. Read it all.".into(),
            behind: true,
            new: vec!["1. Read it all.".into()],
            gone: vec!["1. Read.".into()],
        });
        assert_eq!(facts(&skill), ["/mail · Changed by you"]);
        assert_eq!(warnings(&skill), [(BEHIND.into(), Tone::Warning)]);
        let text = text_of(&skill, "1. Sing.".into());
        assert_eq!(text.original.as_deref(), Some("1. Read it all."));
        assert_eq!((text.new.len(), text.gone.len()), (1, 1));

        let mut told = Instructions {
            text: "Be kind.".into(),
            original: "Look first.\nBe brief.".into(),
            from: Some("Be brief.".into()),
        };
        let text = instructions(&told);
        assert_eq!(
            (text.new, text.gone),
            (vec!["Look first.".to_owned()], Vec::new())
        );
        told.from = None;
        assert_eq!(instructions(&told).original, None);
    }

    /// Pictures of the page, dark and light, with made-up skills. Needs a display, and no session bus:
    /// `GALLERY_PNG=folder DBUS_SESSION_BUS_ADDRESS=unix:path=/none cargo test -p skyarch-settings -- --ignored
    /// skills_gallery`
    #[test]
    #[ignore = "draws pictures, and needs a display"]
    fn skills_gallery() {
        use skyarch_ui::picture::{draw, lay_out, settle};

        gtk::init().unwrap();
        let folder = PathBuf::from(std::env::var_os("GALLERY_PNG").expect("a folder"));
        let theme = ui::Theme::install("");
        let toasts = Toasts::new(&gtk::Box::new(Orientation::Vertical, 0));
        let one = |kind, id: &str, name: &str, description: &str, on: bool| Listed {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            kind,
            status: if on { Status::On } else { Status::Off },
            ..skill()
        };
        let (system, developer, workflow) =
            (SkillKind::System, SkillKind::Developer, SkillKind::Workflow);
        let mut focus = one(
            system,
            "focus-mode",
            "Focus mode",
            "Closes the chat apps and turns on do not disturb.",
            true,
        );
        focus.triggers = vec!["focus mode".into()];
        let mut slides = one(
            system,
            "impress",
            "Slides",
            "How my slides are laid out, and how Impress presents them.",
            true,
        );
        slides.origin = Origin::System;
        slides.changed = None;
        let mut review = one(
            developer,
            "review-changes",
            "review-changes",
            "Reviews uncommitted changes for mistakes before they are committed.",
            true,
        );
        review.programs = vec!["scripts/changed.sh".into()];
        let site = one(
            developer,
            "publish-site",
            "publish-site",
            "How my website is built, checked and published.",
            false,
        );
        let mut morning = one(
            workflow,
            "morning-routine",
            "Morning routine",
            "Goes through the unread mail in the default mail app and sums it up in three groups.",
            true,
        );
        morning.changed = Some(skyarch_skills::edit::Changed {
            original: String::new(),
            behind: true,
            new: vec!["x".into()],
            gone: Vec::new(),
        });
        let mut report = one(
            workflow,
            "weekly-report",
            "Weekly report",
            "Gathers what I did this week and writes the mail about it.",
            true,
        );
        report.schedule = Some("Fri 16:00".into());
        let all = vec![focus, slides, review, site, morning, report];
        let told = Instructions {
            text: "You are the desktop agent of skyarch, a Linux desktop.\nThe user asks by voice or by typing; carry the request \
                   out on their desktop with the skyarch tools, or answer it.\nAnswer me in Finnish, in one sentence.\nStart with \
                   observe to see the screen."
                .into(),
            original: "You are the desktop agent of skyarch, a Linux desktop.\nObserve again after acting.".into(),
            from: Some("You are the desktop agent of skyarch, a Linux desktop.".into()),
        };
        for scheme in ["dark", "light"] {
            theme.scheme(scheme);
            for (name, listed) in [("", all.clone()), ("empty-", Vec::new())] {
                let page = SkillsPage::new(&toasts);
                let within = gtk::Box::new(Orientation::Vertical, 0);
                within.append(page.root());
                let window = gtk::Window::new();
                window.set_default_size(720, 760);
                within.set_margin_start(24);
                within.set_margin_end(24);
                within.set_margin_top(24);
                within.set_margin_bottom(24);
                window.set_child(Some(&within));
                window.present();
                settle();
                page.show(listed);
                page.show_told(Some(told.clone()));
                for kind in SkillKind::ALL {
                    let stack = page._bar.root().next_sibling().and_downcast::<gtk::Stack>();
                    stack
                        .expect("the tabs' pages")
                        .set_visible_child_name(&kind.to_string());
                    settle();
                    lay_out(&within);
                    draw(&within, scheme, &folder, &format!("skills-{name}{kind}"));
                }
                if name.is_empty() {
                    page.edit(&instructions(&told), Arc::new(|_| Ok(())));
                    settle();
                    lay_out(&within);
                    draw(&within, scheme, &folder, "instructions-editor");
                }
                window.destroy();
            }
        }
    }
}
