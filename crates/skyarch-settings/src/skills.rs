//! The skills: instructions that the agents follow. A tab for each kind, which is who uses them; in it which are on,
//! what each may do, and adding and deleting the person's own.
//!
//! What there is comes from their files, read anew when these change; skyarch's daemon turns them on and off.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Orientation, gio, glib};
use skyarch_skills::{Listed, Origin, SkillKind, Status, developer};
use skyarch_system::{Error, skills};
use skyarch_ui::{self as ui, Row, Toasts, Tone, Variant};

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
            "What you turn on or off counts from the next start of a developer agent. A start in a terminal of your own \
             gets none of them.",
            "Claude Code, Pi and OpenCode can be given skills for one start. Codex and Antigravity have no way for \
             that, so they don't get these.",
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
    place: Place,
    toasts: Toasts,
    tabs: [Tab; 3],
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
        let tabs = SkillKind::ALL.map(|kind| {
            let body = gtk::Box::new(Orientation::Vertical, 12);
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
            "One that you add is a folder with a SKILL.md, or that file alone. If it has programs of its own, it stays \
             off until you have seen what they may do.",
            Tone::Plain,
        ));
        let this = Rc::new(SkillsPage {
            place: Place::new(&page),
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
        self.place.root()
    }

    /// Reads the skills anew, and watches the files of those there are.
    fn read(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let listed = away(skyarch_skills::list).await;
            if let (Some(this), Some(listed)) = (this.upgrade(), listed) {
                this.watch(&listed);
                this.show(listed);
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
        if skill.origin == Origin::User {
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
            Box::new(|this, skill| this.open(skill)),
        )];
        if skill.problem.is_none() {
            choices.push((
                "lucide-code-symbolic",
                "Change with a developer agent".into(),
                Box::new(|this, skill| {
                    let which = format!("{}/{}", skill.kind, skill.id);
                    asks_shell(WRITE, Some(which), &this.toasts);
                }),
            ));
        }
        if skill.problem.is_none() && skill.origin == Origin::User {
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

    /// Opens its file in what the person edits text with: they may have made something else of Markdown's app.
    fn open(self: &Rc<Self>, skill: &Listed) {
        let file = gio::File::for_path(skill.file());
        let Some(editor) = gio::AppInfo::default_for_type("text/plain", false) else {
            self.toasts.show(
                "No app opens text files. Choose one in Default apps.",
                Tone::Bad,
            );
            return;
        };
        let context = self.root().display().app_launch_context();
        if let Err(error) = editor.launch(&[file], Some(&context)) {
            self.toasts.show(error.message(), Tone::Bad);
        }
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
    let mut lines = vec![match skill.kind {
        SkillKind::Workflow => format!("/{} · {}", skill.id, skill.from()),
        SkillKind::System if !skill.triggers.is_empty() => {
            let phrases = said(&skill.triggers);
            format!("When you say {phrases} · {}", skill.from())
        }
        SkillKind::System | SkillKind::Developer => skill.from().to_owned(),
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

/// Turns it off, and with that its schedule, and puts it in the trash.
fn delete(skill: &Listed) -> Result<(), Error> {
    if skill.status != Status::Off {
        skills::turn(&skill.id, false)?;
    }
    gio::File::for_path(&skill.dir)
        .trash(gio::Cancellable::NONE)
        .map_err(|error| Error::Failed(format!("It wasn't deleted: {}.", error.message())))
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
        let warnings = warnings(&skill);
        assert_eq!(warnings, [("It can't be used: no name".into(), Tone::Bad)]);
    }
}
