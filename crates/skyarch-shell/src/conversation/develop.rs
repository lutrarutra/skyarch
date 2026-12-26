//! The card's field for programming: what is typed there goes to the person's developer agent, in a terminal, and not
//! to skyarch's. The button left of the send button switches to it and back, and so does its shortcut. Under the field
//! a line shows the folder the agent works in, to be changed with a click, also for a temporary project, a skill for
//! the system agent, icons for the apps, or skyarch itself ([`Aim`]). A second button says which agent it is, the same choice as in Settings,
//! Agents, and a third with which model it is started: the agent's own setting, or one that is kept for that agent and
//! given to it at each start. Beside them is whether it may use the desktop: off until the person ticks it, and kept for
//! each folder.
//!
//! The person typed and sent it themselves, so there is no card to approve. The shell opens the terminal as it opens
//! an app's (`tasks`), and nothing on the bus does this: neither the agent nor one of its commands can have it done.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant, SystemTime};

use gtk::prelude::*;
use gtk::{Align, Label, Orientation, glib};
use skyarch_apps::coding::{self, Aim, Model, Models};
use skyarch_apps::temporary;
use skyarch_own::Places;
use skyarch_settings::logo::agent_icon_name;
use skyarch_skills::SkillKind;
use skyarch_system::agents::SKYARCH;
use skyarch_ui::{self as ui, Size, Variant, icon};

use super::card::room_around;
use super::view::LIST_ONE;
use crate::fits::InLines;
use crate::shortcuts;
use crate::watch::{self, AgentOption, Source};

/// How many of the last folders are offered.
const RECENT: usize = 5;
/// How long what was pasted stays for the agent to read.
const PASTED_FOR: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// How long the models an agent listed are shown again without asking it.
const LISTED_FOR: Duration = Duration::from_secs(10 * 60);
/// From how many models on there is a field to search them.
const SEARCHED: usize = 9;
/// The most of the list of models that is seen at once, in pixels at the usual size of text; all of the menu has to fit on
/// the screen with large text too.
const LIST_MOST: f64 = 264.0;
/// What comes over that list where it is a long one: the field to search it, and the model that is chosen.
const BESIDE_LIST: f64 = 90.0;
/// How tall a menu may be where nobody says how much room there is.
const LIST_LOW: i32 = 240;
/// What a menu has around its list, with the gap to the bar or the screen's edge, in pixels. With 12 a menu under its button
/// is turned over at the edge.
const AROUND: i32 = 18;

/// A developer agent that programs for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Developer {
    pub id: String,
    pub name: String,
    /// Their own installation, not skyarch's copy.
    pub own: bool,
    /// It can be let use the desktop.
    pub desktop: bool,
}

impl Developer {
    fn of(agent: &AgentOption, own: bool) -> Developer {
        Developer {
            id: agent.id.clone(),
            name: agent.name.clone(),
            own,
            desktop: agent.terminal.desktop,
        }
    }

    /// All there are: of one agent there may be two.
    fn all(agents: &[AgentOption]) -> Vec<Developer> {
        let of = |agent: &AgentOption| {
            let AgentOption { terminal, .. } = agent;
            let own = terminal.own.is_some().then(|| Developer::of(agent, true));
            let copy = terminal.copy.then(|| Developer::of(agent, false));
            own.into_iter().chain(copy)
        };
        agents.iter().flat_map(of).collect()
    }
}

/// Which of them it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Who {
    /// The daemon, which knows, hasn't said.
    #[default]
    Unknown,
    /// The one the person chose, or the only one.
    One(Developer),
    /// They have to choose.
    Several(Vec<Developer>),
    /// None is installed.
    Nobody,
}

impl Who {
    fn one(&self) -> Option<&Developer> {
        match self {
            Who::One(one) => Some(one),
            _ => None,
        }
    }

    fn of(agents: &[AgentOption]) -> Who {
        // Until the daemon has asked the others it lists skyarch's own alone.
        if agents.iter().all(|agent| agent.id == SKYARCH) {
            return Who::Unknown;
        }
        let chosen = |agent: &AgentOption| Some(Developer::of(agent, agent.terminal.develops?));
        if let Some(one) = agents.iter().find_map(chosen) {
            return Who::One(one);
        }
        let all = Developer::all(agents);
        match all.is_empty() {
            true => Who::Nobody,
            false => Who::Several(all),
        }
    }
}

/// A developer agent to start with what was typed.
#[derive(Debug)]
pub struct Start {
    pub developer: Developer,
    pub folder: PathBuf,
    /// What it makes, if that isn't a project in the folder.
    pub aim: Option<Aim>,
    /// The ID of the skill it changes, if that is what it does.
    pub skill: Option<String>,
    /// The model it is told to use, if not the one of its own setting.
    pub model: Option<String>,
    /// Empty: it is only opened there.
    pub task: String,
    /// What was attached.
    pub files: Vec<Source>,
    /// On the next free workspace.
    pub apart: bool,
    /// It may use the desktop.
    pub desktop: bool,
}

impl Start {
    /// The task as the agent gets it: with where the files are. One that was pasted becomes a file.
    pub fn words(&self) -> io::Result<String> {
        let paths = self.files.iter().map(|source| match source {
            Source::File(path) => Ok(path.clone()),
            Source::Bytes(bytes) => pasted(bytes),
        });
        let paths = paths.collect::<io::Result<Vec<PathBuf>>>()?;
        Ok(with_files(&self.task, &paths))
    }
}

fn with_files(task: &str, files: &[PathBuf]) -> String {
    if files.is_empty() {
        return task.to_owned();
    }
    let files: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
    let begin = match task.is_empty() {
        true => String::new(),
        false => format!("{task}\n\n"),
    };
    format!("{begin}Look at these files:\n{}", files.join("\n"))
}

/// Writes what was pasted where the agent can read it: beside other things that may go, and not for long.
fn pasted(bytes: &[u8]) -> io::Result<PathBuf> {
    let folder = glib::user_cache_dir().join("skyarch/pasted");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)?;
    let old = |entry: &fs::DirEntry| {
        let changed = entry.metadata().and_then(|about| about.modified()).ok();
        let age = changed.and_then(|at| SystemTime::now().duration_since(at).ok());
        age.is_some_and(|age| age > PASTED_FOR)
    };
    for entry in fs::read_dir(&folder)?.flatten().filter(old) {
        let _ = fs::remove_file(entry.path());
    }
    let name = format!("{}.{}", glib::uuid_string_random(), ending(bytes));
    let at = folder.join(name);
    let mut new = fs::OpenOptions::new();
    let mut file = new.write(true).create_new(true).mode(0o600).open(&at)?;
    file.write_all(bytes)?;
    Ok(at)
}

/// What a file with these `bytes` is called at its end, by which agents know a picture.
fn ending(bytes: &[u8]) -> &'static str {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xFF, 0xD8, ..] => "jpg",
        [b'G', b'I', b'F', b'8', ..] => "gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "webp",
        [b'%', b'P', b'D', b'F', ..] => "pdf",
        _ => "txt",
    }
}

/// Is told the folder that was picked, if one was.
pub type Picked = Box<dyn FnOnce(Option<PathBuf>)>;

/// Starts it, or says why not.
pub type Starts = Box<dyn Fn(&Start) -> Result<(), String>>;
/// Has a folder picked, beginning in this one.
pub type Picks = Box<dyn Fn(Option<&Path>, Picked)>;

/// Is told which models there are, or why that couldn't be asked.
pub type ToldModels = Box<dyn FnOnce(Result<Models, String>)>;
/// Asks which models this agent can be started with.
pub type AsksModels = Box<dyn Fn(&Developer, ToldModels)>;

/// What the field for programming asks of its owner.
pub struct Develops {
    /// Starts it, and hides the card; or says why not.
    pub start: Starts,
    /// Has the person pick a folder in a window, beginning in this one. The card is away meanwhile.
    pub pick: Picks,
    /// Opens the settings where developer agents are installed.
    pub settings: Box<dyn Fn()>,
    /// Asks an agent for its models, in the background.
    pub models: AsksModels,
}

#[cfg(test)]
impl Develops {
    /// For a card that starts nothing.
    pub fn nothing() -> Develops {
        Develops {
            start: Box::new(|_| Ok(())),
            pick: Box::new(|_, picked| picked(None)),
            settings: Box::new(|| {}),
            models: Box::new(|_, _| {}),
        }
    }
}

/// The button, and the line under the field.
pub struct Develop {
    pub button: gtk::ToggleButton,
    pub line: gtk::Box,
    place: Chip,
    /// Whether it may use the desktop, there once the folder and the agent are known.
    desktop: gtk::CheckButton,
    /// That the agent can't be let.
    without: Label,
    /// Which agent it is.
    which: Chip,
    /// Which model that is started with, there once the agent is known.
    model: Chip,
    /// That there is none, and the way to one.
    nobody: gtk::Box,
    /// What comes of it, where that isn't a project in a folder.
    expect: Label,
    note: Label,
    who: RefCell<Who>,
    /// All of them.
    all: RefCell<Vec<Developer>>,
    folder: RefCell<Option<PathBuf>>,
    aim: Cell<Option<Aim>>,
    /// The ID of the skill that is to be changed, with an aim that is one.
    skill: RefCell<Option<String>>,
    home: PathBuf,
    owner: Develops,
    /// The model for the agent there is; none is the agent's own setting.
    chosen: RefCell<Option<Model>>,
    /// What each agent listed, by its ID and whether it is the person's own, and when.
    listed: RefCell<HashMap<(String, bool), (Instant, Models)>>,
    /// The agents that are being asked.
    asked: RefCell<Vec<Developer>>,
    /// The part of the open menu that is for the models of this agent.
    shows: RefCell<Option<(Developer, gtk::Box)>>,
    /// Told when it is another agent, or the line is as tall as something else.
    changed: RefCell<Option<Box<dyn Fn()>>>,
    /// Who it was before one was chosen here, until the daemon has kept that.
    before: RefCell<Option<Who>>,
    me: Weak<Develop>,
}

impl Develop {
    pub fn new(owner: Develops) -> Rc<Develop> {
        let button = gtk::ToggleButton::new();
        button.set_child(Some(&icon("lucide-code-symbolic")));
        button.add_css_class("develop");
        button.set_valign(Align::Fill);
        // The keyboard stays in the field.
        button.set_focus_on_click(false);
        shortcuts::follow(&button, |button| {
            button.set_tooltip_text(Some(&shortcuts::beside(
                "Start a developer agent",
                "develop",
            )));
        });
        button.update_property(&[gtk::accessible::Property::Label("Start a developer agent")]);

        let line = gtk::Box::new(Orientation::Vertical, 6);
        line.add_css_class("develop-line");
        line.set_visible(false);
        let row = gtk::Box::new(Orientation::Horizontal, 0);
        row.set_layout_manager(Some(InLines::new()));
        let place = Chip::new("lucide-folder-open-symbolic", "What it works on, and where");
        row.append(&place.root);
        let which = Chip::new("lucide-bot-symbolic", "Which agent does the programming");
        row.append(&which.root);
        let model = Chip::new("lucide-sliders-horizontal-symbolic", "Which model it uses");
        row.append(&model.root);
        let desktop = ui::checkbox("May use the desktop");
        desktop.set_focus_on_click(false);
        desktop.set_tooltip_text(Some(
            "It sees and uses the windows on its workspace, and what it sees goes to its provider.",
        ));
        row.append(&desktop);
        let without = Label::new(None);
        without.set_ellipsize(gtk::pango::EllipsizeMode::End);
        row.append(&without);
        let nobody = gtk::Box::new(Orientation::Horizontal, 10);
        let none = Label::new(Some("No developer agent is installed yet."));
        none.set_ellipsize(gtk::pango::EllipsizeMode::End);
        nobody.append(&none);
        let settings = ui::button("Open Settings", Variant::Outline);
        ui::dress(&settings, Variant::Outline, Size::Small);
        settings.set_focus_on_click(false);
        nobody.append(&settings);
        row.append(&nobody);
        line.append(&row);
        let expect = Label::new(None);
        expect.set_wrap(true);
        expect.set_xalign(0.0);
        line.append(&expect);
        let note: Label = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Alert)
            .property("wrap", true)
            .property("xalign", 0.0f32)
            .property("visible", false)
            .build();
        note.add_css_class("note");
        line.append(&note);

        let this = Rc::new_cyclic(|me| Develop {
            button,
            line,
            place,
            desktop,
            without,
            which,
            model,
            nobody,
            expect,
            note,
            who: RefCell::default(),
            all: RefCell::default(),
            folder: RefCell::default(),
            aim: Cell::default(),
            skill: RefCell::default(),
            home: glib::home_dir(),
            owner,
            chosen: RefCell::default(),
            listed: RefCell::default(),
            asked: RefCell::default(),
            shows: RefCell::default(),
            changed: RefCell::default(),
            before: RefCell::default(),
            me: me.clone(),
        });
        let me = this.me.clone();
        this.place.root.set_create_popup_func(move |_| {
            if let Some(this) = me.upgrade() {
                this.offer_folders();
            }
        });
        let me = this.me.clone();
        this.desktop.connect_toggled(move |desktop| {
            // Of a temporary project nothing is kept.
            let this = me
                .upgrade()
                .filter(|this| this.aim.get() != Some(Aim::Temporary));
            if let Some(folder) = this.and_then(|this| this.place())
                && let Err(e) = coding::keep_desktop(&folder, desktop.is_active())
            {
                eprintln!("skyarch-shell: keeping whether it may use the desktop: {e}");
            }
        });
        let me = this.me.clone();
        this.which.root.set_create_popup_func(move |_| {
            if let Some(this) = me.upgrade() {
                this.offer_agents();
            }
        });
        let me = this.me.clone();
        this.model.root.set_create_popup_func(move |_| {
            if let Some(this) = me.upgrade() {
                this.offer_models();
            }
        });
        let me = this.me.clone();
        settings.connect_clicked(move |_| {
            if let Some(this) = me.upgrade() {
                (this.owner.settings)();
            }
        });
        this.show();
        this
    }

    /// Calls `changed` when it is another agent, or the line is as tall as something else.
    pub fn connect_changed(&self, changed: impl Fn() + 'static) {
        self.changed.replace(Some(Box::new(changed)));
    }

    /// The buttons with a menu, and that.
    pub fn menus(&self) -> [(&gtk::MenuButton, &gtk::Popover); 3] {
        [&self.place, &self.which, &self.model].map(|chip| (&chip.root, &chip.menu))
    }

    /// Whether one of these menus is open.
    pub fn is_choosing(&self) -> bool {
        self.menus().iter().any(|(_, menu)| menu.is_visible())
    }

    pub fn is_on(&self) -> bool {
        self.button.is_active()
    }

    /// The name of the agent, where it is known which.
    pub fn name(&self) -> Option<String> {
        self.who.borrow().one().map(|one| one.name.clone())
    }

    /// What the field asks for.
    pub fn question(&self) -> String {
        match (self.aim.get(), self.name()) {
            (Some(Aim::Skill(_)), _) if self.skill.borrow().is_some() => {
                "What should be different in it?".to_owned()
            }
            (Some(Aim::Skill(kind)), _) => match kind {
                SkillKind::System => "What should the system agent know or do?",
                SkillKind::Developer => "What should your developer agents know or do?",
                SkillKind::Workflow => "What should the workflow do?",
            }
            .to_owned(),
            (Some(Aim::Skyarch), _) => "What should be different in skyarch?".to_owned(),
            (Some(Aim::Icons), _) => "What should the icons look like?".to_owned(),
            (_, Some(name)) => format!("What should {name} build?"),
            (_, None) => "What should be built?".to_owned(),
        }
    }

    /// What Enter does, in words.
    pub fn enter(&self) -> String {
        match &*self.who.borrow() {
            Who::One(one) => match self.aim.get() {
                Some(Aim::Skill(_)) if self.skill.borrow().is_some() => {
                    format!("Have {} change it", one.name)
                }
                Some(Aim::Skill(SkillKind::Workflow)) => {
                    format!("Have {} write the workflow", one.name)
                }
                Some(Aim::Skill(_)) => format!("Have {} write the skill", one.name),
                Some(Aim::Skyarch) => format!("Have {} change skyarch", one.name),
                Some(Aim::Icons) => format!("Have {} draw the icons", one.name),
                _ => format!("Start {}", one.name),
            },
            Who::Nobody => "Open Settings".to_owned(),
            _ => "Start".to_owned(),
        }
    }

    /// The daemon has said what there is.
    pub fn show_agents(&self, agents: &[AgentOption]) {
        let (who, all) = (Who::of(agents), Developer::all(agents));
        // Once it is known it stays so without the daemon, which has no part in this.
        if who == Who::Unknown {
            return;
        }
        let new = *self.all.borrow() != all;
        self.all.replace(all);
        // The choice made here isn't kept yet.
        let waits = self.before.borrow().is_some();
        if !waits && *self.who.borrow() != who {
            self.who.replace(who);
        } else if !new {
            return;
        }
        self.show();
    }

    /// The field is for this now, or no longer.
    pub fn turned(&self, on: bool) {
        self.line.set_visible(on);
        if on {
            // Another start may have been elsewhere since. One that was picked here stays.
            let mut folder = self.folder.borrow_mut();
            if folder.is_none() {
                *folder = coding::folders().into_iter().next();
            }
            drop(folder);
            self.show();
        } else {
            self.folder.take();
            self.aim.take();
            self.skill.take();
        }
    }

    /// The folder it works in, or for a temporary project the one it is to be like.
    fn place(&self) -> Option<PathBuf> {
        match self.aim.get() {
            None => self.folder.borrow().clone(),
            Some(Aim::Skill(kind)) => skyarch_skills::user_dir(kind),
            Some(Aim::Skyarch) => Places::user().map(|places| places.source()),
            Some(Aim::Icons) => skyarch_draw::guide::folder(),
            Some(Aim::Temporary) => Some(temporary::folder().ok()?.join(today())),
        }
    }

    fn choose(&self, one: Developer) {
        let chosen = Who::One(one.clone());
        if *self.who.borrow() == chosen {
            return;
        }
        let was = self.who.replace(chosen);
        self.before.borrow_mut().get_or_insert(was);
        self.show();
        // As in Settings, Agents, whose choice it is.
        let me = self.me.clone();
        let sent = one.clone();
        watch::agents_call(
            "SetDeveloper",
            (one.id, one.own),
            move |done: Result<(), String>| {
                let Some(this) = me.upgrade() else { return };
                // Another one was chosen since, and is told of in its turn.
                if this.who.borrow().one() != Some(&sent) {
                    return;
                }
                let before = this.before.take();
                if let Err(e) = done {
                    eprintln!("skyarch-shell: keeping which developer agent it is: {e}");
                    if let Some(before) = before {
                        this.who.replace(before);
                        this.show();
                    }
                    this.say(Some("Your choice couldn't be kept."));
                }
            },
        );
    }

    fn show(&self) {
        let who = self.who.borrow().clone();
        let one = who.one();
        let anybody = who != Who::Nobody;
        self.nobody.set_visible(!anybody);
        self.place.root.set_visible(anybody);
        let home = |folder: &PathBuf| coding::short(folder, &self.home);
        let (image, words) = match self.aim.get() {
            Some(aim) => {
                let words = match &*self.skill.borrow() {
                    Some(id) => format!("Change {id}"),
                    None => title(aim).to_owned(),
                };
                (picture(aim), words)
            }
            None => {
                let folder = self.folder.borrow().as_ref().map(home);
                let words = folder.unwrap_or_else(|| "Choose a folder".into());
                ("lucide-folder-open-symbolic", words)
            }
        };
        self.place.say(image, &words);
        // Also a single one: it says who will do it, and leads to others.
        self.which.root.set_visible(anybody);
        match &who {
            Who::One(one) => self.which.say(&agent_icon_name(&one.id), &one.name),
            Who::Unknown => self.which.say("lucide-bot-symbolic", NOT_KNOWN),
            _ => self.which.say("lucide-bot-symbolic", "Choose an agent"),
        }
        let model = one.and_then(|one| coding::model(&one.id));
        self.model.root.set_visible(one.is_some());
        let named = model.as_ref().map_or("Default model", |model| &model.name);
        self.model.say("lucide-sliders-horizontal-symbolic", named);
        let (tip, spoken) = match &model {
            Some(model) => (
                format!("Which model it uses: {}", model.id),
                format!("Model: {}", model.name),
            ),
            None => (
                "Which model it uses: that of its own setting".to_owned(),
                "Model: default".to_owned(),
            ),
        };
        self.model.root.set_tooltip_text(Some(&tip));
        let spoken = gtk::accessible::Property::Label(&spoken);
        self.model.root.update_property(&[spoken]);
        self.chosen.replace(model);
        let place = self.place();
        let can = one.is_some_and(|one| one.desktop);
        self.desktop.set_visible(place.is_some() && can);
        // As it was for this folder.
        self.desktop
            .set_active(place.is_some_and(|folder| coding::uses_desktop(&folder)));
        let without = one.filter(|one| !one.desktop);
        self.without.set_visible(without.is_some());
        if let Some(one) = without {
            let words = format!("{} can't use the desktop", one.name);
            self.without.set_text(&words);
        }
        let expect = self.aim.get().filter(|_| anybody).map(expect);
        self.expect.set_visible(expect.is_some());
        self.expect.set_text(&expect.unwrap_or_default());
        self.say(None);
    }

    /// Says `why` nothing is started, or takes that away.
    fn say(&self, why: Option<&str>) {
        self.note.set_text(why.unwrap_or_default());
        self.note.set_visible(why.is_some());
        if let Some(changed) = &*self.changed.borrow() {
            changed();
        }
    }

    /// Starts the agent with `task` and `files`, `apart` or not. Where something is missing it has the person choose
    /// that, or says why not; then nothing is started, and what they typed is to stay.
    pub fn start(&self, task: &str, files: Vec<Source>, apart: bool) -> bool {
        let who = self.who.borrow().clone();
        let developer = match who {
            Who::One(one) => one,
            Who::Several(_) => {
                self.which.root.popup();
                return false;
            }
            Who::Nobody => {
                (self.owner.settings)();
                return false;
            }
            Who::Unknown => {
                let why =
                    "Which developer agents there are isn't known while the system agent is off.";
                self.say(Some(why));
                return false;
            }
        };
        let aim = self.aim.get();
        let Some(folder) = self.place() else {
            self.place.root.popup();
            return false;
        };
        // Said here, where the words are still in the field.
        if aim == Some(Aim::Skyarch)
            && let Some(Err(e)) = Places::user().map(|places| places.official())
        {
            self.say(Some(&format!("skyarch can't be changed from here: {e}.")));
            return false;
        }
        let start = Start {
            desktop: developer.desktop && self.desktop.is_active(),
            developer,
            folder,
            aim,
            skill: self.skill.borrow().clone(),
            model: self.chosen.borrow().as_ref().map(|model| model.id.clone()),
            task: task.to_owned(),
            files,
            apart,
        };
        match (self.owner.start)(&start) {
            Ok(()) => true,
            Err(why) => {
                self.say(Some(&why));
                false
            }
        }
    }

    pub fn set_folder(&self, folder: PathBuf) {
        self.folder.replace(Some(folder));
        self.aim.take();
        self.skill.take();
        self.show();
    }

    /// It makes this, and no project in a folder.
    pub fn set_aim(&self, aim: Aim) {
        self.aim.set(Some(aim));
        self.skill.take();
        self.show();
    }

    /// It changes the skill `id`, which is of the kind `kind`.
    pub fn set_skill(&self, kind: SkillKind, id: &str) {
        self.aim.set(Some(Aim::Skill(kind)));
        self.skill.replace(Some(id.to_owned()));
        self.show();
    }

    /// Fills the menu: what isn't a project in a folder, the last folders, another one, a new one.
    fn offer_folders(&self) {
        let list = gtk::Box::new(Orientation::Vertical, 0);
        let skills = SkillKind::ALL.map(Aim::Skill);
        let others = [Aim::Skyarch, Aim::Icons, Aim::Temporary];
        for aim in skills.into_iter().chain(others) {
            let me = self.me.clone();
            let image = icon(picture(aim));
            if aim == Aim::Skyarch {
                image.set_pixel_size(14);
                image.add_css_class("app-icon");
            }
            list.append(&item(image, title(aim), Some(&about(aim)), move || {
                if let Some(this) = me.upgrade() {
                    this.place.menu.popdown();
                    this.set_aim(aim);
                }
            }));
        }
        list.append(&gtk::Separator::new(Orientation::Horizontal));
        let recent = coding::folders();
        let any = !recent.is_empty();
        for folder in recent.into_iter().take(RECENT) {
            let words = coding::short(&folder, &self.home);
            let me = self.me.clone();
            list.append(&item(
                icon("lucide-folder-open-symbolic"),
                &words,
                None,
                move || {
                    if let Some(this) = me.upgrade() {
                        this.place.menu.popdown();
                        this.set_folder(folder.clone());
                    }
                },
            ));
        }
        if any {
            list.append(&gtk::Separator::new(Orientation::Horizontal));
        }
        let me = self.me.clone();
        list.append(&item(
            icon("lucide-search-symbolic"),
            "Another folder…",
            None,
            move || {
                if let Some(this) = me.upgrade() {
                    this.place.menu.popdown();
                    this.pick();
                }
            },
        ));
        let me = self.me.clone();
        list.append(&item(
            icon("lucide-plus-symbolic"),
            "New folder…",
            None,
            move || {
                if let Some(this) = me.upgrade() {
                    this.name_new();
                }
            },
        ));
        self.place.offers(&list);
    }

    /// Fills the menu of the agents that can be chosen, the present one marked.
    fn offer_agents(&self) {
        let list = gtk::Box::new(Orientation::Vertical, 0);
        let (all, who) = (self.all.borrow(), self.who.borrow());
        if *who == Who::Unknown {
            list.append(&said(
                "Which agents you have is known in a moment, once the system agent is on.",
            ));
        }
        for one in all.iter() {
            let twice = all.iter().filter(|other| other.id == one.id).count() > 1;
            let whose = twice.then_some(match one.own {
                true => "Yours",
                false => "Comes with skyarch",
            });
            let image: gtk::Image = glib::Object::builder()
                .property("icon-name", agent_icon_name(&one.id))
                .property("pixel-size", 16)
                .property("accessible-role", gtk::AccessibleRole::Presentation)
                .build();
            image.add_css_class("app-icon");
            let (me, chosen) = (self.me.clone(), one.clone());
            let item = item(image, &one.name, whose, move || {
                if let Some(this) = me.upgrade() {
                    this.which.menu.popdown();
                    this.choose(chosen.clone());
                }
            });
            if who.one() == Some(one) {
                mark(&item);
            }
            list.append(&item);
        }
        list.append(&gtk::Separator::new(Orientation::Horizontal));
        let me = self.me.clone();
        list.append(&item(
            icon("lucide-plus-symbolic"),
            "Get another one…",
            None,
            move || {
                if let Some(this) = me.upgrade() {
                    this.which.menu.popdown();
                    (this.owner.settings)();
                }
            },
        ));
        self.which.offers(&list);
    }

    /// Fills the menu of the models that the agent can be started with, the present one marked. Those it lists come when
    /// it has said them; the others are there at once.
    fn offer_models(&self) {
        let Some(one) = self.who.borrow().one().cloned() else {
            return;
        };
        let list = gtk::Box::new(Orientation::Vertical, 0);
        let own = format!("As {} is set itself", one.name);
        let default = self.model_item("Default", Some(&own), None);
        if self.chosen.borrow().is_none() {
            mark(&default);
        }
        list.append(&default);
        list.append(&gtk::Separator::new(Orientation::Horizontal));
        let models = gtk::Box::new(Orientation::Vertical, 0);
        list.append(&models);
        self.shows.replace(Some((one.clone(), models.clone())));
        self.model.offers(&list);

        models.append(&said(&format!("Asking {} for its models…", one.name)));
        self.offer_another(&models);
        // They may come while it is open, and it stays where it is: so there is room for them already, and it opens on the
        // same side each time.
        self.model.fits(&list, list_most() + scaled(BESIDE_LIST));
        let key = (one.id.clone(), one.own);
        let listed = self.listed.borrow().get(&key).cloned();
        if let Some((_, told)) = listed.filter(|(at, _)| at.elapsed() < LISTED_FOR) {
            return self.show_models(&models, &told);
        }
        if self.asked.borrow().contains(&one) {
            return;
        }
        self.asked.borrow_mut().push(one.clone());
        let me = self.me.clone();
        (self.owner.models)(
            &one.clone(),
            Box::new(move |told| {
                if let Some(this) = me.upgrade() {
                    this.told_models(&one, told);
                }
            }),
        );
    }

    /// `one` has said which models it has, or couldn't.
    fn told_models(&self, one: &Developer, told: Result<Models, String>) {
        self.asked.borrow_mut().retain(|asked| asked != one);
        let told = told.unwrap_or_else(|e| {
            eprintln!("skyarch-shell: asking {} for its models: {e}", one.name);
            Models::unknown(&format!("{} couldn't be asked for its models.", one.name))
        });
        // Else the next time may be better, as after a sign-in.
        if told.why.is_none() {
            let key = (one.id.clone(), one.own);
            let now = Instant::now();
            self.listed.borrow_mut().insert(key, (now, told.clone()));
        }
        let shows = self.shows.borrow().clone();
        if let Some((of, models)) = shows
            && of == *one
        {
            self.show_models(&models, &told);
        }
    }

    /// Fills `models`, a part of the menu, with what its agent has `told`.
    fn show_models(&self, models: &gtk::Box, told: &Models) {
        // What had the keyboard goes: another takes it.
        let had = models.focus_child().is_some();
        while let Some(old) = models.first_child() {
            models.remove(&old);
        }
        let chosen = self.chosen.borrow().clone();
        let long = told.models.len() >= SEARCHED;
        // One they typed, or that is no longer listed, or that is somewhere in a long list.
        let apart = chosen
            .as_ref()
            .filter(|chosen| long || told.models.iter().all(|model| model.id != chosen.id));
        if let Some(apart) = apart {
            let about = Some(apart.about.as_str()).filter(|about| !about.is_empty());
            let item = self.model_item(&apart.name, about, Some(apart));
            mark(&item);
            models.append(&item);
        }
        if let Some(why) = &told.why {
            models.append(&said(why));
        }
        if !told.models.is_empty() {
            let list = gtk::Box::new(Orientation::Vertical, 0);
            let items: Vec<(String, gtk::Button)> = (told.models.iter())
                .map(|model| {
                    let about = Some(model.about.as_str()).filter(|about| !about.is_empty());
                    let item = self.model_item(&model.name, about, Some(model));
                    if chosen.as_ref().is_some_and(|chosen| chosen.id == model.id) {
                        mark(&item);
                    }
                    list.append(&item);
                    (format!("{} {}", model.id, model.name).to_lowercase(), item)
                })
                .collect();
            if long {
                models.append(&searches(items));
            }
            let scroller = gtk::ScrolledWindow::new();
            scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            scroller.set_propagate_natural_height(true);
            scroller.set_propagate_natural_width(true);
            scroller.set_overlay_scrolling(false);
            scroller.set_max_content_height(list_most());
            scroller.set_child(Some(&list));
            models.append(&scroller);
            leaves_room_for_bar(&scroller, &list);
        }
        if told.takes {
            self.offer_another(models);
        }
        if let Some(list) = models.parent().and_downcast::<gtk::Box>() {
            self.model.has_bar(&list);
        }
        if had {
            models.child_focus(gtk::DirectionType::TabForward);
        }
    }

    /// The last entry: a name the agent didn't list.
    fn offer_another(&self, models: &gtk::Box) {
        if models.first_child().is_some() {
            models.append(&gtk::Separator::new(Orientation::Horizontal));
        }
        let me = self.me.clone();
        let image = icon("lucide-plus-symbolic");
        models.append(&item(image, "Another model…", None, move || {
            if let Some(this) = me.upgrade() {
                this.name_model();
            }
        }));
    }

    /// An entry that has the agent started with `model`; without one, by its own setting.
    fn model_item(&self, words: &str, about: Option<&str>, model: Option<&Model>) -> gtk::Button {
        let me = self.me.clone();
        let model = model.cloned();
        let image = icon("lucide-sliders-horizontal-symbolic");
        item(image, words, about, move || {
            if let Some(this) = me.upgrade() {
                this.model.menu.popdown();
                this.choose_model(model.as_ref());
            }
        })
    }

    /// Has the menu ask for a model's name, as the agent's option takes it.
    fn name_model(&self) {
        let Some(one) = self.who.borrow().one().cloned() else {
            return;
        };
        self.shows.take();
        let words = format!("A model's name, as {} knows it", one.name);
        let wrong = "That can't be one: it is a single word and doesn't begin with a dash.";
        let list = asks_name(&words, "Name", wrong, {
            let me = self.me.clone();
            move |typed| {
                let id = typed.trim();
                if !coding::is_model(id) {
                    return false;
                }
                if let Some(this) = me.upgrade() {
                    this.model.menu.popdown();
                    let listed = this.listed.borrow();
                    let listed = listed.get(&(one.id.clone(), one.own));
                    let known =
                        listed.and_then(|(_, told)| told.models.iter().find(|m| m.id == id));
                    let model = known.cloned().unwrap_or_else(|| Model {
                        id: id.to_owned(),
                        name: id.to_owned(),
                        about: String::new(),
                    });
                    this.choose_model(Some(&model));
                }
                true
            }
        });
        self.model.menu.set_child(Some(&list));
        list.child_focus(gtk::DirectionType::TabForward);
    }

    /// Has the agent there is be started with `model` from now on.
    fn choose_model(&self, model: Option<&Model>) {
        let one = self.who.borrow().one().cloned();
        let kept = one.map(|one| coding::keep_model(&one.id, model));
        self.show();
        if let Some(Err(e)) = kept {
            eprintln!("skyarch-shell: keeping the model of a developer agent: {e}");
            self.say(Some("Your choice couldn't be kept."));
        }
    }

    fn pick(&self) {
        let me = self.me.clone();
        let from = self.folder.borrow().clone();
        let before = from.clone();
        (self.owner.pick)(
            from.as_deref(),
            Box::new(move |picked| {
                if let (Some(this), Some(folder)) = (me.upgrade(), picked.or(before)) {
                    this.set_folder(folder);
                }
            }),
        );
    }

    /// Has the menu ask for a new folder's name. It goes beside the last one, else into the home folder, and is made
    /// when the agent is started.
    fn name_new(&self) {
        let last = coding::folders().into_iter().next();
        let beside = last.as_deref().and_then(Path::parent);
        let within = beside.filter(|folder| folder.starts_with(&self.home));
        let within = within.unwrap_or(&self.home).to_owned();
        let words = format!("New folder in {}", coding::short(&within, &self.home));
        let me = self.me.clone();
        let wrong = "A folder can't be called that, or a file is.";
        let list = asks_name(&words, "Name", wrong, move |typed| {
            let Some(folder) = named(&within, typed) else {
                return false;
            };
            if let Some(this) = me.upgrade() {
                this.place.menu.popdown();
                this.set_folder(folder);
            }
            true
        });
        self.place.menu.set_child(Some(&list));
        list.child_focus(gtk::DirectionType::TabForward);
    }
}

/// What the agent's button says before the daemon has said which there are.
const NOT_KNOWN: &str = "Agent not known yet";

/// A field in a menu under `words`, for a name; `takes` says whether what was typed can be one, and has it then. If
/// not, `wrong` is said.
fn asks_name(
    words: &str,
    hint: &str,
    wrong: &str,
    takes: impl Fn(&str) -> bool + 'static,
) -> gtk::Box {
    let list = gtk::Box::new(Orientation::Vertical, 0);
    let heading = Label::new(Some(words));
    heading.add_css_class("heading");
    heading.set_xalign(0.0);
    heading.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    list.append(&heading);
    let name = field(hint, words);
    let why = said(wrong);
    why.set_visible(false);
    let says = why.clone();
    name.connect_activate(move |name| {
        if !takes(&name.text()) {
            name.add_css_class("wrong");
            says.set_visible(true);
        }
    });
    let says = why.clone();
    name.connect_changed(move |name| {
        name.remove_css_class("wrong");
        says.set_visible(false);
    });
    list.append(&name);
    list.append(&why);
    list
}

/// A field to type in, in a menu.
fn field(hint: &str, spoken: &str) -> gtk::Entry {
    let field = gtk::Entry::new();
    field.add_css_class("new-folder");
    field.set_placeholder_text(Some(hint));
    field.set_width_chars(28);
    field.update_property(&[gtk::accessible::Property::Label(spoken)]);
    field
}

/// A field that leaves of `items`, each with the words it is found by, those that have all that is typed. Enter
/// takes the first.
fn searches(items: Vec<(String, gtk::Button)>) -> gtk::Entry {
    let search = field("Search models", "Search models");
    let items = Rc::new(items);
    let all = items.clone();
    search.connect_changed(move |search| {
        let typed = search.text().to_lowercase();
        for (words, item) in all.iter() {
            item.set_visible(typed.split_whitespace().all(|word| words.contains(word)));
        }
    });
    search.connect_activate(move |search| {
        let mut left = items.iter().filter(|(_, item)| item.get_visible());
        if let Some((_, first)) = left.next().filter(|_| !search.text().trim().is_empty()) {
            first.emit_clicked();
        }
    });
    search
}

/// A sentence in a menu, which is nothing to choose.
fn said(words: &str) -> Label {
    let said = Label::new(Some(words));
    said.add_css_class("said");
    said.set_xalign(0.0);
    said.set_wrap(true);
    said.set_max_width_chars(40);
    said
}

/// Marks `item` of a menu as the present one.
fn mark(item: &gtk::Button) {
    let inside = item.child().and_downcast::<gtk::Box>();
    let mark = icon("lucide-check-symbolic");
    mark.set_hexpand(true);
    mark.set_halign(Align::End);
    inside.expect("its line").append(&mark);
    item.update_state(&[gtk::accessible::State::Selected(Some(true))]);
}

fn title(aim: Aim) -> &'static str {
    match aim {
        Aim::Skill(kind) => kind.title(),
        Aim::Skyarch => "skyarch feature",
        Aim::Icons => "skyarch icons",
        Aim::Temporary => "A temporary project",
    }
}

fn picture(aim: Aim) -> &'static str {
    match aim {
        Aim::Skill(SkillKind::System) => "lucide-monitor-symbolic",
        Aim::Skill(SkillKind::Developer) => "lucide-code-symbolic",
        Aim::Skill(SkillKind::Workflow) => "lucide-zap-symbolic",
        Aim::Skyarch => "skyarch",
        Aim::Icons => "lucide-image-symbolic",
        Aim::Temporary => "lucide-clock-symbolic",
    }
}

/// What it is, under its title in the menu.
fn about(aim: Aim) -> String {
    match aim {
        Aim::Skill(SkillKind::System) => {
            "For the system agent, which follows it when it fits".into()
        }
        Aim::Skill(SkillKind::Developer) => "For the developer agents you start here".into(),
        Aim::Skill(SkillKind::Workflow) => "You start it yourself, with / and its name".into(),
        Aim::Skyarch => "Built into your own version of skyarch".into(),
        Aim::Icons => "New icons for your apps, in a style you describe".into(),
        Aim::Temporary => goes(temporary::kept_for()),
    }
}

/// When a temporary project goes: its files one by one, each `after` nobody used it for so long.
fn goes(after: Option<String>) -> String {
    match after {
        Some(after) => format!("Deleted when unused for {after}"),
        None => "Kept until you or the system delete it".into(),
    }
}

/// What to expect of it, under the field.
fn expect(aim: Aim) -> String {
    match aim {
        Aim::Skill(kind) => format!(
            "It is saved with your {}. You turn it on when it is done.",
            kind.named()
        ),
        Aim::Skyarch => {
            "The first build takes several minutes. Nothing changes until you say yes at the end."
                .into()
        }
        Aim::Icons => {
            "You see them in Settings, Icons first. Your apps keep their icons until you press Use there."
                .into()
        }
        Aim::Temporary => format!(
            "In a new folder of its own. {}.",
            goes(temporary::kept_for())
        ),
    }
}

/// Today as a folder's name: `dec-25`.
fn today() -> String {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let now = glib::DateTime::now_local().ok();
    let month = |now: &glib::DateTime| MONTHS.get(usize::try_from(now.month()).ok()? - 1);
    match now.as_ref().and_then(|now| Some((month(now)?, now))) {
        Some((month, now)) => format!("{month}-{}", now.day_of_month()),
        None => "project".into(),
    }
}

/// The folder called `name` in `within`; None where that is no name.
fn named(within: &Path, name: &str) -> Option<PathBuf> {
    let name = name.trim();
    let is_name = !name.is_empty() && !matches!(name, "." | "..") && !name.contains(['/', '\0']);
    let folder = is_name.then(|| within.join(name))?;
    // A file is in its place.
    (!folder.exists() || folder.is_dir()).then_some(folder)
}

/// A small button that says what is chosen, and has the menu to change it.
struct Chip {
    root: gtk::MenuButton,
    image: gtk::Image,
    words: Label,
    menu: gtk::Popover,
}

impl Chip {
    fn new(icon_name: &str, tooltip: &str) -> Chip {
        let root = gtk::MenuButton::new();
        root.add_css_class("chip");
        root.set_focus_on_click(false);
        root.set_tooltip_text(Some(tooltip));
        let inside = gtk::Box::new(Orientation::Horizontal, 6);
        let image = icon(icon_name);
        inside.append(&image);
        let words = Label::new(None);
        words.set_ellipsize(gtk::pango::EllipsizeMode::Start);
        // A long one leaves room for the others.
        words.set_max_width_chars(28);
        inside.append(&words);
        inside.append(&icon("lucide-chevron-down-symbolic"));
        root.set_child(Some(&inside));
        let menu = gtk::Popover::new();
        menu.add_css_class("app-menu");
        menu.set_has_arrow(false);
        // Its edge under the button's, however wide it is.
        menu.set_halign(Align::Start);
        root.set_popover(Some(&menu));
        Chip {
            root,
            image,
            words,
            menu,
        }
    }

    /// Puts `list` in the menu, which is about to open.
    fn offers(&self, list: &gtk::Box) {
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_propagate_natural_width(true);
        // Seen where there is more, which nothing else tells.
        scroller.set_overlay_scrolling(false);
        scroller.set_child(Some(list));
        self.menu.set_child(Some(&scroller));
        self.fits(list, 0);
    }

    /// Has the menu, which is about to open, do so where `list` fits, also once it is `more` higher; else it scrolls.
    fn fits(&self, list: &gtk::Box, more: i32) {
        let Some(scroller) = self.menu.child().and_downcast::<gtk::ScrolledWindow>() else {
            return;
        };
        let needs = list.measure(Orientation::Vertical, -1).1;
        let (side, most) = opens(needs + more, room_around(&self.root));
        self.menu.set_position(side);
        scroller.set_max_content_height(most);
        self.has_bar(list);
    }

    /// Leaves room for the menu's bar where all of `list`, which is in it, is higher than the menu may be.
    fn has_bar(&self, list: &gtk::Box) {
        if let Some(scroller) = self.menu.child().and_downcast::<gtk::ScrolledWindow>()
            && list.measure(Orientation::Vertical, -1).1 > scroller.max_content_height()
        {
            leaves_room_for_bar(&scroller, list);
        }
    }

    fn say(&self, icon_name: &str, words: &str) {
        self.image.set_icon_name(Some(icon_name));
        self.words.set_text(words);
        self.root
            .update_property(&[gtk::accessible::Property::Label(words)]);
    }
}

/// On which side of its button a menu opens whose list `needs` this height, with so much `room` over the button and under
/// it, and how high the list can be there. Under it where all of it fits, as it hides neither the field nor the chats
/// there; else where there is more room. GTK would turn a menu that is too high for its side over, but not make it higher.
fn opens(needs: i32, room: Option<(i32, i32)>) -> (gtk::PositionType, i32) {
    let Some((over, under)) = room.map(|(over, under)| (over - AROUND, under - AROUND)) else {
        return (gtk::PositionType::Bottom, LIST_LOW);
    };
    if needs <= under || over <= under {
        (gtk::PositionType::Bottom, under.max(LIST_ONE))
    } else {
        (gtk::PositionType::Top, over.max(LIST_ONE))
    }
}

/// The most height of the list of models.
fn list_most() -> i32 {
    scaled(LIST_MOST)
}

/// This height at the person's size of text.
fn scaled(height: f64) -> i32 {
    (height * ui::text_scale().min(1.5)) as i32
}

/// Has `scroller` be wide enough for all of `list` and its bar: GTK takes the bar's width from the list.
fn leaves_room_for_bar(scroller: &gtk::ScrolledWindow, list: &gtk::Box) {
    let bar = scroller.vscrollbar().measure(Orientation::Horizontal, -1).1;
    // A least width of what is in it goes for nothing where it can't scroll sideways.
    scroller.set_width_request(list.measure(Orientation::Horizontal, -1).1 + bar);
}

fn item(
    image: gtk::Image,
    words: &str,
    detail: Option<&str>,
    act: impl Fn() + 'static,
) -> gtk::Button {
    let item = gtk::Button::new();
    item.add_css_class("menu-item");
    let inside = gtk::Box::new(Orientation::Horizontal, 8);
    inside.append(&image);
    let label = Label::new(Some(words));
    label.set_ellipsize(gtk::pango::EllipsizeMode::Start);
    label.set_max_width_chars(48);
    label.set_xalign(0.0);
    match detail {
        Some(detail) => {
            let lines = gtk::Box::new(Orientation::Vertical, 0);
            lines.append(&label);
            let detail = Label::new(Some(detail));
            detail.add_css_class("detail");
            detail.set_xalign(0.0);
            detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
            detail.set_max_width_chars(60);
            lines.append(&detail);
            inside.append(&lines);
        }
        None => inside.append(&label),
    }
    item.set_child(Some(&inside));
    let spoken = detail.map_or_else(|| words.to_owned(), |detail| format!("{words}. {detail}"));
    item.update_property(&[gtk::accessible::Property::Label(&spoken)]);
    item.connect_clicked(move |_| act());
    item
}

#[cfg(test)]
mod tests {
    use skyarch_system::agents::InTerminal;

    use super::*;

    fn agent(id: &str, own: bool, copy: bool, develops: Option<bool>) -> AgentOption {
        AgentOption {
            id: id.into(),
            name: id.to_uppercase(),
            terminal: InTerminal {
                own: own.then_some(None),
                copy,
                develops,
                ..InTerminal::default()
            },
            ..AgentOption::default()
        }
    }

    #[test]
    fn who_programs_is_chosen_asked_or_nobody() {
        let one = |id: &str, own| Developer {
            id: id.into(),
            name: id.to_uppercase(),
            own,
            desktop: false,
        };
        let skyarch = agent("skyarch", false, false, None);
        assert_eq!(Who::of(&[]), Who::Unknown);
        assert_eq!(Who::of(std::slice::from_ref(&skyarch)), Who::Unknown);
        let none = [skyarch.clone(), agent("a", false, false, None)];
        assert_eq!(Who::of(&none), Who::Nobody);
        let chosen = [
            agent("a", true, true, None),
            agent("b", false, true, Some(false)),
        ];
        assert_eq!(Who::of(&chosen), Who::One(one("b", false)));
        let several = [
            skyarch,
            agent("a", true, true, None),
            agent("b", false, true, None),
        ];
        let all = vec![one("a", true), one("a", false), one("b", false)];
        assert_eq!(Who::of(&several), Who::Several(all));
    }

    #[test]
    fn what_is_attached_is_named_in_the_task() {
        let files = [PathBuf::from("/a/b c.png"), PathBuf::from("/d.pdf")];
        assert_eq!(with_files("Do it", &[]), "Do it");
        assert_eq!(
            with_files("Do it", &files),
            "Do it\n\nLook at these files:\n/a/b c.png\n/d.pdf"
        );
        assert_eq!(with_files("", &files[1..]), "Look at these files:\n/d.pdf");
        assert_eq!(ending(b"\x89PNG\r\n"), "png");
        assert_eq!(ending(b"RIFF\0\0\0\0WEBPVP8"), "webp");
        assert_eq!(ending("words".as_bytes()), "txt");
    }

    #[test]
    fn a_new_folder_has_a_name() {
        let within = Path::new("/no such folder");
        assert_eq!(named(within, " site "), Some(within.join("site")));
        for wrong in ["", "  ", ".", "..", "a/b", "/etc"] {
            assert_eq!(named(within, wrong), None, "{wrong:?}");
        }
        assert_eq!(named(Path::new("/etc"), "passwd"), None);
    }

    /// The first menu with two folders, that of the agents, and that of the models before they are listed, beside a
    /// button that has this much room over and under it.
    #[test]
    fn a_menu_opens_where_it_fits() {
        use gtk::PositionType::{Bottom, Top};

        let (folders, agents) = (388, 140);
        let models = 120 + (LIST_MOST + BESIDE_LIST) as i32;
        // A new card in the middle of 1440x900 and 1728x1080, one low on the screen, and one with an open chat.
        for room in [(545, 289), (615, 399), (760, 70), (740, 95)] {
            for needs in [folders, models] {
                let (side, most) = opens(needs, Some(room));
                assert_eq!(side, Top, "{needs} in {room:?}");
                assert!(needs <= most, "{needs} in {room:?}");
            }
        }
        // It hides nothing where all of it fits below.
        assert_eq!(opens(agents, Some((545, 289))), (Bottom, 289 - AROUND));
        assert_eq!(opens(folders, Some((800, 388 + AROUND))), (Bottom, folders));
        assert_eq!(opens(folders, Some((800, 387 + AROUND))).0, Top);
        // Where it fits on neither side it scrolls on the one with more room.
        assert_eq!(opens(folders, Some((100, 300))), (Bottom, 300 - AROUND));
        assert_eq!(opens(folders, Some((300, 100))), (Top, 300 - AROUND));
        assert_eq!(opens(folders, Some((5, 5))), (Bottom, LIST_ONE));
        assert_eq!(opens(folders, None), (Bottom, LIST_LOW));
    }

    /// Pictures of what a developer agent can be started for, as the usage gallery's: with `GALLERY_PNG`, and a home that
    /// holds nothing.
    #[test]
    #[ignore = "draws pictures, and needs a display"]
    fn develop_gallery() {
        use skyarch_ui::picture::{draw, lay_out, settle};

        let theme = crate::usage::gallery::start();
        let folder = PathBuf::from(std::env::var_os("GALLERY_PNG").expect("a folder"));
        for scheme in ["dark", "light"] {
            theme.scheme(scheme);
            let develop = Develop::new(Develops::nothing());
            develop.offer_folders();
            // As where there is room below.
            let list = develop
                .place
                .menu
                .child()
                .and_downcast::<gtk::ScrolledWindow>();
            list.expect("its list").set_max_content_height(700);
            let window = crate::usage::gallery::out_of(&develop.place.menu);
            settle();
            let shown = window.child().expect("the menu");
            lay_out(&shown);
            draw(&shown, scheme, &folder, "overlay-develop");
            window.destroy();
        }
    }
}
