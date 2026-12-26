//! The skills: instructions that the agent follows when they are called for, by name or by what one asks. Which are
//! on, what each may do, and adding and deleting the person's own.
//!
//! What there is comes from their files, read anew when these change; skyarch's daemon turns them on and off.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Orientation, gio, glib};
use skyarch_skills::{Listed, Origin, Status};
use skyarch_system::{Error, skills};
use skyarch_ui::{self as ui, Row, Toasts, Tone, Variant};

use crate::pieces::{Place, Rows, Switch, away, persons, shows, tried, window_of};

const ICON: &str = "lucide-book-open-symbolic";
/// Several files change at once when a skill is saved.
const SETTLE: Duration = Duration::from_millis(150);

/// The page. Keep it for as long as it's shown.
pub struct SkillsPage {
    place: Place,
    toasts: Toasts,
    empty: gtk::Box,
    /// Without whether they are on: that is on the switches, which keep the keyboard so.
    rows: Rows<Listed>,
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
        page.append(&ui::muted(
            "A skill tells the agent how to do something your way. Type / where you ask to choose one, or ask for \
             what it does.",
        ));
        let empty = ui::nothing(ICON, "No skills yet.");
        page.append(&empty);
        let rows = Rows::new();
        page.append(rows.list());
        let adds = gtk::Box::new(Orientation::Horizontal, 8);
        let folder = ui::button_with_icon("lucide-plus-symbolic", "Add a folder", Variant::Outline);
        ui::speak(&folder, "Add a skill from its folder");
        let file = ui::button("Add a file", Variant::Outline);
        ui::speak(&file, "Add a skill from a file");
        let written =
            ui::button_with_icon("lucide-code-symbolic", "Have one written", Variant::Solid);
        ui::speak(&written, "Have a coding agent write a skill");
        adds.append(&written);
        adds.append(&folder);
        adds.append(&file);
        page.append(&adds);
        page.append(&ui::notice(
            "The agent remembers one for you: when it has done something as you like it, say “remember how I do this”. For \
             more than that, have a coding agent write one: you say what it should do, and turn it on when it is done.",
            Tone::Plain,
        ));
        page.append(&ui::notice(
            "One that you add is a folder with a SKILL.md, or that file alone. If it has programs of its own, it stays \
             off until you have seen what they may do.",
            Tone::Plain,
        ));
        let this = Rc::new(SkillsPage {
            place: Place::new(&page),
            toasts: toasts.clone(),
            empty,
            rows,
            switches: RefCell::default(),
            watched: RefCell::default(),
            soon: Cell::new(false),
        });
        for (button, whole) in [(folder, true), (file, false)] {
            let this = Rc::downgrade(&this);
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.choose(whole);
                }
            });
        }
        let toasts = toasts.clone();
        written.connect_clicked(move |_| shows("write-skill", &toasts));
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
        let folders = skyarch_skills::roots().into_iter().map(|(_, root)| root);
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
        self.empty.set_visible(listed.is_empty());
        self.rows.list().set_visible(!listed.is_empty());
        let shown = listed.iter().map(|skill| Listed {
            status: match skill.status {
                Status::On => Status::Off,
                status => status,
            },
            ..skill.clone()
        });
        self.rows
            .show(shown.collect(), |skill| self.row(skill).upcast());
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
            .with_icon(ICON)
            .with(&act(
                "lucide-file-text-symbolic",
                &format!("Open {name} in the text editor"),
                SkillsPage::open,
            ));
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
    fn choose(self: &Rc<Self>, whole: bool) {
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Add a skill");
        let this = Rc::downgrade(self);
        let chosen = move |chosen: Result<gio::File, glib::Error>| {
            let path = chosen.ok().and_then(|file| file.path());
            if let (Some(this), Some(path)) = (this.upgrade(), path) {
                this.add(path);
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

    fn add(self: &Rc<Self>, from: PathBuf) {
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let added = away(move || add(&from)).await;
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
    warnings
}

/// How it is called and where it is from, and what it may do: a line each.
fn facts(skill: &Listed) -> Vec<String> {
    let mut lines = vec![format!("/{} · {}", skill.id, skill.from())];
    if let Some(schedule) = &skill.schedule {
        lines.push(format!("Runs by itself while it is on: {schedule}"));
    }
    lines.extend(skill.tools.iter().map(|tool| format!("Tool {tool}.")));
    lines
}

/// Copies the skill at `from` to the person's, and turns it on if it is words alone. What became of it.
fn add(from: &std::path::Path) -> Result<String, String> {
    let root = skyarch_skills::user_dir().ok_or("There is no home folder.")?;
    let skill = skyarch_skills::add(&root, from)
        .map_err(|why| format!("It can't be added: {}.", why.0.trim_end_matches('.')))?;
    let name = &skill.header.name;
    if !skill.header.tools.is_empty() {
        return Ok(format!(
            "{name} is added. Look at what its tools may do, then turn it on."
        ));
    }
    match skills::turn(&skill.id, true) {
        Ok(()) => Ok(format!(
            "{name} is added and on. Call it with /{}.",
            skill.id
        )),
        Err(why) => Err(format!("{name} is added, but still off. {why}")),
    }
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
            origin: Origin::User,
            dir: "/nowhere".into(),
            status: Status::On,
            tools: Vec::new(),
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
