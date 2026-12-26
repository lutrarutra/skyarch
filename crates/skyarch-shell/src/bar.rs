//! The bar of one monitor: a layer-shell surface along its top edge, or its bottom one (the
//! `bar-position` setting).
//!
//! Left, the skyarch mark, the Apps menu (`launcher`), and the workspaces (1–5 always, more when
//! they exist), each a group: its number, then one icon per app with windows there. The workspace
//! the monitor shows is checked, as is the app with the focused window, which AT-SPI reports as
//! pressed, so the agent reads the bar as a person sees it. An app with several windows there
//! shows their count; past four apps, the rest fold into a "+N" menu. A window that asks for
//! attention puts a dot on its app, and an outline on its workspace while the person is
//! elsewhere; while the agent acts, and a moment after, a ring marks the app it acts in (the
//! focused one: its keys and clicks go there). A mark by a workspace's number tells what
//! skyarch's own chats there do (`conversation::Mark`): yellow while one waits for the person's
//! approval (the whole group is, while they are elsewhere), a ring that turns while one works, red or blue for
//! one that ended in an error or done while they were elsewhere. A click on an app focuses its window used last
//! there, then its others in turn; a middle click opens another window; the right button's menu
//! opens one, pins the app in the Apps menu or unpins it, hides its windows, and closes them.
//!
//! The windows hidden from a workspace (Super + M) stay in its group, as an icon of their own with a
//! dashed outline, which is orange while one of them asks for attention. A click brings back the one
//! used last. A "+N" that holds one has that outline too. A workspace that has nothing else stays in the bar for them.
//!
//! After the apps come the developer agents that run in terminals there (`coders`), each as its own logo with the mark
//! of how it stands (`sign`); one that waits makes the group yellow as well. A window that holds nothing else has no
//! icon of the terminal's beside them. Past three, the most pressing show and all are in the list behind a "+N"
//! of their own. A click brings the agent's window and its tab, also one that was hidden or closed a moment ago, which
//! has the dashed outline meanwhile; the other buttons do what they do on the terminal.
//!
//! Middle, the agent's status: off, ready (green), acting (a ring that turns) or waiting for you (yellow), with the microphone
//! to talk to it (`voice::Indicator`: red while it is open); a pointer that rests on it sees what the models
//! take of the computer (`load`). Right, the kill switch's keys while the agent works, how the
//! system stands and the background apps (`status`), the clock, the button that opens the settings and the one
//! of the power menu (`power`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Label, Orientation, ToggleButton, gdk, glib};
use gtk4_layer_shell::{Edge, Layer, LayerShell};
use skyarch_settings::app_icon::AppIcon;
use skyarch_settings::logo::agent_icon_name;

use crate::coders::{Logo, arranged};
use crate::conversation::{Mark, Marks};
use crate::cover::{self, Look, Over};
use crate::launcher::Launcher;
use crate::load::panel::Panel;
use crate::power::Power;
use crate::shelf::Entry;
use crate::shortcuts;
use crate::sign::{self, Badge, Sign};
use crate::status;
use crate::tasks::{MenuItem, Tasks, app_menu, dispatch, fill_menu};
use crate::voice::Indicator;
use crate::watch::{Agent, Workspaces};

/// The bar's height, in layout pixels: its rule and an even rest, so that what is in it can be in the middle.
const HEIGHT: i32 = 39;
/// The skyarch mark's size, in layout pixels.
const MARK: i32 = 22;
/// An app's icon size, in layout pixels.
const ICON: i32 = 18;
/// What to do while the agent is off.
fn to_start() -> String {
    match shortcuts::said("conversation") {
        Some(keys) => format!("To start it again: {keys}, then Start the agent"),
        None => "To start it again: the conversation, then Start the agent".into(),
    }
}
/// Workspaces shown even when empty.
const ALWAYS: i64 = 5;
/// Sizes in the list of a workspace's agents, in layout pixels, and its longest folder, in characters.
const LISTED_ICON: i32 = 20;
const LISTED_SIGN: i32 = 13;
const FOLDER_CHARS: i32 = 34;
/// Apps shown on a workspace before the rest fold into "+N".
const SHOWN_APPS: usize = 4;
/// The size of the mark at a workspace's number, in layout pixels.
const NUMBER_SIGN: i32 = 9;
/// The longest goal shown in the pill, in characters; the rest is cut with an ellipsis.
const GOAL_CHARS: i32 = 60;
/// How long the ring stays on the app the agent acted in after it stops: most actions take a
/// tenth of a second, too short to see.
const RING_LINGER: Duration = Duration::from_millis(1500);

/// Which edge of the monitor the bar is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Position {
    #[default]
    Top,
    Bottom,
}

impl Position {
    /// The setting's value: `top` or `bottom`; anything else is the top.
    pub fn parse(value: &str) -> Position {
        match value {
            "bottom" => Position::Bottom,
            _ => Position::Top,
        }
    }

    /// Where the bar's menus open: away from the edge.
    fn menus(self) -> gtk::PositionType {
        match self {
            Position::Top => gtk::PositionType::Bottom,
            Position::Bottom => gtk::PositionType::Top,
        }
    }
}

pub struct Bar {
    window: ApplicationWindow,
    /// The monitor's connector name, as Hyprland calls it.
    connector: String,
    tasks: Rc<Tasks>,
    position: Cell<Position>,
    launcher: Rc<Launcher>,
    status: Rc<status::Area>,
    spaces_box: gtk::Box,
    spaces: RefCell<Vec<Space>>,
    /// The workspaces on the monitor, and the one it shows.
    existing: RefCell<Vec<i64>>,
    active: Cell<i64>,
    /// What the agent's chats do on each workspace.
    marks: RefCell<Marks>,
    /// The agent is acting, or stopped less than `RING_LINGER` ago: the ring shows.
    acting: Cell<bool>,
    /// Counts the agent's changes between acting and not, so a ring's end that is due finds
    /// whether the agent acted again since.
    acting_changes: Cell<u64>,
    pill: gtk::Box,
    /// Its mark: a plain ring while the agent is off.
    dot: gtk::Box,
    stands: Badge,
    /// What a screen reader announces of it.
    live: gtk::Box,
    state: Label,
    detail: Label,
    voice: Rc<Indicator>,
    /// What the models take of the computer, for a pointer that rests on the pill.
    load: Rc<Panel>,
    stop: Label,
}

/// One workspace in the bar.
struct Space {
    id: i64,
    root: gtk::Box,
    number: ToggleButton,
    /// Of the workspace's [`Mark`].
    mark: Badge,
    apps: gtk::Box,
    items: RefCell<Vec<Item>>,
    /// The apps folded away, and the "+N" button that lists them.
    folded: Rc<RefCell<Vec<Entry>>>,
    more: gtk::MenuButton,
    more_label: Label,
    coders: gtk::Box,
    logos: RefCell<Vec<LogoItem>>,
    /// All the workspace's agents, and the "+N" button that lists them where not all show.
    all_logos: Rc<RefCell<Vec<Logo>>>,
    more_coders: gtk::MenuButton,
    more_coders_label: Label,
}

/// One developer agent on a workspace.
struct LogoItem {
    pid: u32,
    logo: Rc<RefCell<Logo>>,
    button: ToggleButton,
    image: gtk::Image,
    badge: Badge,
    dot: gtk::Box,
    menu: gtk::Popover,
}

/// One app on a workspace.
struct Item {
    key: String,
    /// It stands for the app's hidden windows.
    hidden: bool,
    entry: Rc<RefCell<Entry>>,
    button: ToggleButton,
    image: gtk::Image,
    count: Label,
    dot: gtk::Box,
    menu: gtk::Popover,
    icon: RefCell<Option<AppIcon>>,
}

impl Bar {
    pub fn new(
        app: &Application,
        monitor: &gdk::Monitor,
        tasks: &Rc<Tasks>,
        status: &Rc<status::Status>,
        power: &Rc<Power>,
        position: Position,
    ) -> Rc<Bar> {
        let connector = monitor
            .connector()
            .map(|c| c.to_string())
            .unwrap_or_default();
        let window = ApplicationWindow::new(app);
        window.add_css_class("bar");
        window.set_title(Some("skyarch bar"));
        window.init_layer_shell();
        window.set_layer(Layer::Top);
        window.set_namespace(Some("skyarch-bar"));
        window.set_monitor(Some(monitor));
        window.auto_exclusive_zone_enable();
        window.set_default_size(-1, HEIGHT);

        let row = gtk::CenterBox::new();
        row.add_css_class("rule");
        row.set_height_request(HEIGHT);

        let left = gtk::Box::new(Orientation::Horizontal, 6);
        // The skyarch mark in its own colours, read out as the name.
        let mark: gtk::Image = glib::Object::builder()
            .property("icon-name", "skyarch")
            .property("pixel-size", MARK)
            .property("accessible-role", gtk::AccessibleRole::Img)
            .build();
        mark.update_property(&[gtk::accessible::Property::Label("skyarch")]);
        mark.add_css_class("mark");
        left.append(&mark);
        let launcher = Launcher::new(app, monitor, tasks);
        left.append(launcher.button());
        let rule = gtk::Separator::new(Orientation::Vertical);
        rule.add_css_class("between");
        left.append(&rule);
        let spaces_box: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Horizontal)
            .property("spacing", 4)
            .property("accessible-role", gtk::AccessibleRole::Group)
            .build();
        spaces_box.update_property(&[gtk::accessible::Property::Label("Workspaces")]);
        left.append(&spaces_box);
        row.set_start_widget(Some(&left));

        // What is the agent's: how it stands, and the microphone to talk to it.
        let pill = gtk::Box::new(Orientation::Horizontal, 8);
        // The status is a live region: a screen reader announces its changes.
        let live: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Horizontal)
            .property("spacing", 10)
            .property("accessible-role", gtk::AccessibleRole::Status)
            .build();
        pill.add_css_class("pill");
        pill.set_valign(Align::Center);
        let dot = gtk::Box::new(Orientation::Horizontal, 0);
        dot.add_css_class("dot");
        dot.set_valign(Align::Center);
        let stands = Badge::new(sign::SIZE);
        let state = label("", &["state"]);
        let detail = label("", &["muted"]);
        detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
        detail.set_max_width_chars(GOAL_CHARS);
        live.append(&dot);
        live.append(stands.widget());
        live.append(&state);
        live.append(&detail);
        pill.append(&live);
        let voice = Indicator::new();
        if let Some(menu) = voice.widget().popover() {
            tasks.follow_menu(&menu);
        }
        pill.append(voice.quiet());
        pill.append(voice.widget());
        row.set_center_widget(Some(&pill));
        let load = Panel::new(&window, &pill, &voice, tasks);

        let right = gtk::Box::new(Orientation::Horizontal, 18);
        let stop = label("", &["muted", "mono"]);
        // On a narrow monitor it gives way to what comes after it.
        stop.set_ellipsize(gtk::pango::EllipsizeMode::End);
        shortcuts::follow(&stop, |stop| {
            stop.set_text(&shortcuts::beside("stop agent", "stop"));
        });
        right.append(&stop);
        let status = status::Area::new(app, monitor, status);
        right.append(status.root());
        // Of the two that take the keyboard only one is open.
        let apps = Rc::downgrade(&launcher);
        status.connect_opened(move || {
            if let Some(apps) = apps.upgrade() {
                apps.close();
            }
        });
        let panel = Rc::downgrade(&status);
        launcher.button().connect_clicked(move |_| {
            if let Some(panel) = panel.upgrade() {
                panel.close();
            }
        });
        let clock = label("", &["clock"]);
        right.append(&clock);
        let buttons = gtk::Box::new(Orientation::Horizontal, 14);
        buttons.append(&settings_button(tasks));
        buttons.append(&power.button(monitor));
        right.append(&buttons);
        row.set_end_widget(Some(&right));
        tick(clock);

        window.set_child(Some(&row));
        let bar = Rc::new(Bar {
            window,
            connector,
            tasks: tasks.clone(),
            position: Cell::new(position),
            launcher,
            status,
            spaces_box,
            spaces: RefCell::default(),
            existing: RefCell::default(),
            active: Cell::new(0),
            marks: RefCell::default(),
            acting: Cell::new(false),
            acting_changes: Cell::new(0),
            pill,
            dot,
            stands,
            live,
            state,
            detail,
            voice,
            load,
            stop,
        });
        bar.set_position(position);
        bar.show_agent(&Agent::default());
        bar.window.present();
        bar
    }

    pub fn close(&self) {
        for space in self.spaces.borrow_mut().drain(..) {
            space.close();
        }
        self.launcher.destroy();
        self.status.destroy();
        self.load.destroy();
        self.window.close();
    }

    /// The microphone in the bar.
    pub fn voice(&self) -> &Indicator {
        &self.voice
    }

    /// Closes the Apps menu, the status panel and the bar's own menus if they lie over some of an
    /// approval, and says whether one did, or the bar does.
    pub fn uncover(&self, look: Option<&Look>) -> Over {
        let menus = self.launcher.uncover(look) | self.status.uncover(look);
        cover::uncover_menus(look, &self.window, &self.pill).max(menus.into())
    }

    /// The monitor the bar is on, by its connector name.
    pub fn connector(&self) -> &str {
        &self.connector
    }

    /// Moves the bar to the top or the bottom of its monitor.
    pub fn set_position(&self, position: Position) {
        self.position.set(position);
        let (near, far) = match position {
            Position::Top => (Edge::Top, Edge::Bottom),
            Position::Bottom => (Edge::Bottom, Edge::Top),
        };
        self.window.set_anchor(far, false);
        for edge in [near, Edge::Left, Edge::Right] {
            self.window.set_anchor(edge, true);
        }
        if position == Position::Bottom {
            self.window.add_css_class("bottom");
        } else {
            self.window.remove_css_class("bottom");
        }
        self.launcher.set_position(position);
        self.status.set_position(position);
        let direction = match position {
            Position::Top => gtk::ArrowType::Down,
            Position::Bottom => gtk::ArrowType::Up,
        };
        self.voice.set_direction(direction);
        self.load.set_position(position.menus());
        for space in self.spaces.borrow().iter() {
            space.more.set_direction(direction);
            space.more_coders.set_direction(direction);
        }
    }

    /// Opens or closes the Apps menu.
    pub fn toggle_apps(&self) {
        self.status.close();
        self.load.close();
        self.launcher.toggle();
    }

    pub fn is_apps_open(&self) -> bool {
        self.launcher.is_open()
    }

    /// Opens or closes the list of what stands at the bar's end.
    pub fn toggle_status(&self) {
        self.load.close();
        self.status.toggle();
    }

    /// Opens or closes what the models take of the computer.
    pub fn toggle_load(&self) {
        self.launcher.close();
        self.status.close();
        self.load.toggle();
    }

    /// Closes the Apps menu, the status panel and that of the models, which have the keyboard while they are open.
    pub fn close_apps(&self) {
        self.load.close();
        self.launcher.close();
        self.status.close();
    }

    /// Shows this monitor's workspaces.
    pub fn show_workspaces(self: &Rc<Self>, all: &Workspaces) {
        let Some(mine) = all.monitors.get(&self.connector) else {
            return;
        };
        *self.existing.borrow_mut() = mine.existing.clone();
        self.active.set(mine.active);
        self.show_tasks();
    }

    /// Shows what the agent's chats do on each workspace.
    pub fn show_marks(self: &Rc<Self>, marks: &Marks) {
        *self.marks.borrow_mut() = marks.clone();
        self.show_tasks();
    }

    /// Shows the apps on each workspace, as they are now.
    pub fn show_tasks(self: &Rc<Self>) {
        let mut all = self.tasks.spaces();
        let mut logos = self.tasks.logos();
        let mut wanted: Vec<i64> = (1..=ALWAYS).collect();
        wanted.extend(self.existing.borrow().iter().filter(|&&id| id > ALWAYS));
        // Hyprland has no workspace whose windows are all hidden, and so no monitor for it: every
        // bar has it, as it has the first five.
        let away = |id: &&i64| {
            let apps = all.get(id).into_iter().flatten().all(Entry::hidden);
            apps && logos.get(id).into_iter().flatten().all(Logo::is_away)
        };
        wanted.extend(all.keys().chain(logos.keys()).filter(away));
        wanted.sort_unstable();
        wanted.dedup();
        let same = self
            .spaces
            .borrow()
            .iter()
            .map(|space| space.id)
            .eq(wanted.iter().copied());
        if !same {
            self.rebuild(&wanted);
        }
        let active = self.active.get();
        let marks = self.marks.borrow().clone();
        for space in self.spaces.borrow().iter() {
            let entries = all.remove(&space.id).unwrap_or_default();
            let mark = marks.get(&space.id.to_string()).copied();
            let logos = logos.remove(&space.id).unwrap_or_default();
            space.show(self, entries, logos, space.id == active, mark);
        }
        self.launcher.refresh_if_open();
    }

    fn rebuild(self: &Rc<Self>, ids: &[i64]) {
        for space in self.spaces.borrow_mut().drain(..) {
            self.spaces_box.remove(&space.root);
            space.close();
        }
        for &id in ids {
            let space = Space::new(self, id);
            self.spaces_box.append(&space.root);
            self.spaces.borrow_mut().push(space);
        }
        self.set_position(self.position.get());
    }

    /// Shows the agent's status.
    pub fn show_agent(self: &Rc<Self>, agent: &Agent) {
        for class in ["off", "ready", "acting", "waiting"] {
            self.pill.remove_css_class(class);
        }
        let (class, words, detail) = if !agent.running {
            ("off", "Agent off", "· not running".to_owned())
        } else {
            match agent.state.as_str() {
                "acting" => ("acting", "Acting", format!("· {}", agent.goal)),
                // Nothing stands behind it where the person is asked by a command.
                "waiting" if agent.goal.is_empty() => ("waiting", "Waiting for you", String::new()),
                "waiting" => ("waiting", "Waiting for you", format!("· {}", agent.goal)),
                _ => ("ready", "Ready", String::new()),
            }
        };
        self.pill.add_css_class(class);
        self.dot.set_visible(class == "off");
        let stands = match class {
            "off" => None,
            "acting" => Some(Sign::Works),
            "waiting" => Some(Sign::Waits),
            _ => Some(Sign::Ready),
        };
        self.stands.set(stands, false);
        self.load.show_agent(agent);
        self.state.set_label(words);
        self.detail.set_label(&detail);
        self.detail.set_visible(!detail.is_empty());
        self.stop.set_visible(agent.running && agent.is_at_work());
        let to_start = to_start();
        self.live
            .set_tooltip_text((!agent.running).then_some(&to_start));
        self.live
            .update_property(&[gtk::accessible::Property::Description(if agent.running {
                ""
            } else {
                &to_start
            })]);
        let spoken = format!("Agent: {words} {}", detail.trim_start_matches("· "));
        self.live
            .update_property(&[gtk::accessible::Property::Label(spoken.trim())]);
        let acting = class == "acting";
        let change = self.acting_changes.get() + 1;
        self.acting_changes.set(change);
        if acting {
            if !self.acting.replace(true) {
                self.show_tasks();
            }
        } else if self.acting.get() {
            let bar = Rc::downgrade(self);
            glib::timeout_add_local_once(RING_LINGER, move || {
                if let Some(bar) = bar.upgrade()
                    && bar.acting_changes.get() == change
                {
                    bar.acting.set(false);
                    bar.show_tasks();
                }
            });
        }
    }
}

impl Space {
    fn new(bar: &Rc<Bar>, id: i64) -> Space {
        let root: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Horizontal)
            .property("spacing", 0)
            .property("accessible-role", gtk::AccessibleRole::Group)
            .build();
        root.add_css_class("space");
        root.set_valign(Align::Center);
        root.update_property(&[gtk::accessible::Property::Label(&format!("Workspace {id}"))]);

        // The number, and the mark at its top right.
        let mark = Badge::new(NUMBER_SIGN);
        mark.widget().set_halign(Align::End);
        mark.widget().set_valign(Align::Start);
        let face = gtk::Overlay::new();
        face.set_child(Some(&Label::new(Some(&id.to_string()))));
        face.add_overlay(mark.widget());
        let number = ToggleButton::new();
        number.set_child(Some(&face));
        number.add_css_class("workspace");
        number.set_valign(Align::Center);
        number.set_focus_on_click(false);
        // A button is labelled by its label child, which beats a label property.
        number.reset_relation(gtk::AccessibleRelation::LabelledBy);
        number.update_property(&[gtk::accessible::Property::Label(&format!("Workspace {id}"))]);
        let weak = Rc::downgrade(bar);
        number.connect_clicked(move |button| {
            // The check follows Hyprland, not the click: put it back until Hyprland says.
            if let Some(bar) = weak.upgrade() {
                button.set_active(id == bar.active.get());
            }
            dispatch(&format!("hl.dsp.focus({{ workspace = {id} }})"));
        });
        root.append(&number);

        let apps = gtk::Box::new(Orientation::Horizontal, 2);
        apps.add_css_class("tasks");
        root.append(&apps);

        let folded: Rc<RefCell<Vec<Entry>>> = Rc::default();
        let more = gtk::MenuButton::new();
        // A child rather than a label: a label comes with a dropdown arrow.
        let more_label = Label::new(None);
        more.set_child(Some(&more_label));
        more.add_css_class("more");
        more.set_valign(Align::Center);
        more.set_focus_on_click(false);
        more.set_visible(false);
        let popover = gtk::Popover::new();
        popover.add_css_class("app-menu");
        popover.set_has_arrow(false);
        bar.tasks.follow_menu(&popover);
        more.set_popover(Some(&popover));
        let tasks = Rc::downgrade(&bar.tasks);
        let list = folded.clone();
        more.set_create_popup_func(move |more| {
            let (Some(tasks), Some(popover)) = (tasks.upgrade(), more.popover()) else {
                return;
            };
            let items = list
                .borrow()
                .iter()
                .map(|entry| {
                    let tasks = Rc::downgrade(&tasks);
                    let owned = entry.clone();
                    let icon = entry.app.as_ref().map(AppIcon::of).unwrap_or_default();
                    MenuItem::app(describe(entry).0, &icon, move || {
                        if let Some(tasks) = tasks.upgrade() {
                            tasks.activate(&owned);
                        }
                    })
                })
                .collect();
            fill_menu(&popover, &format!("Workspace {id}"), items);
        });
        root.append(&more);

        let coders = gtk::Box::new(Orientation::Horizontal, 2);
        coders.add_css_class("tasks");
        coders.set_visible(false);
        root.append(&coders);
        let all_logos: Rc<RefCell<Vec<Logo>>> = Rc::default();
        let (more_coders, more_coders_label) = Space::agents_button(bar, id, &all_logos);
        root.append(&more_coders);

        Space {
            id,
            root,
            number,
            mark,
            apps,
            items: RefCell::default(),
            folded,
            more,
            more_label,
            coders,
            logos: RefCell::default(),
            all_logos,
            more_coders,
            more_coders_label,
        }
    }

    /// The "+N" of the developer agents, whose list has all that are on the workspace.
    fn agents_button(
        bar: &Rc<Bar>,
        id: i64,
        logos: &Rc<RefCell<Vec<Logo>>>,
    ) -> (gtk::MenuButton, Label) {
        let more = gtk::MenuButton::new();
        let label = Label::new(None);
        more.set_child(Some(&label));
        more.add_css_class("more");
        more.set_valign(Align::Center);
        more.set_focus_on_click(false);
        more.set_visible(false);
        let popover = gtk::Popover::new();
        popover.add_css_class("app-menu");
        popover.add_css_class("agents");
        popover.set_has_arrow(false);
        bar.tasks.follow_menu(&popover);
        more.set_popover(Some(&popover));
        let (tasks, logos) = (Rc::downgrade(&bar.tasks), logos.clone());
        more.set_create_popup_func(move |more| {
            if let (Some(tasks), Some(popover)) = (tasks.upgrade(), more.popover()) {
                fill_agents(&popover, &tasks, id, &logos.borrow());
            }
        });
        (more, label)
    }

    fn close(&self) {
        for item in self.logos.borrow_mut().drain(..) {
            item.menu.unparent();
        }
        for item in self.items.borrow_mut().drain(..) {
            item.menu.unparent();
        }
    }

    fn show(
        &self,
        bar: &Rc<Bar>,
        entries: Vec<Entry>,
        logos: Vec<Logo>,
        active: bool,
        mark: Option<Mark>,
    ) {
        self.number.set_active(active);
        let wants = entries.iter().any(|e| bar.tasks.wants_attention(e))
            || logos.iter().any(|logo| asks(bar, logo));
        let coder_waits = logos.iter().any(|logo| logo.coder.sign == Sign::Waits);
        let waits = mark == Some(Mark::Waiting) || coder_waits;
        let empty = entries.is_empty() && logos.is_empty();
        set_class(&self.root, "current", active);
        set_class(&self.root, "empty", empty);
        set_class(&self.root, "needs", wants && !active);
        set_class(&self.root, "waits", waits && !active);
        let mut spoken = match (empty, wants) {
            (true, _) => format!("Workspace {}, empty", self.id),
            (false, true) => format!("Workspace {}, a window wants attention", self.id),
            (false, false) => format!("Workspace {}", self.id),
        };
        self.mark.set(mark.map(Mark::sign), false);
        let said = mark.map(|mark| match mark {
            Mark::Waiting => "The agent waits for you",
            Mark::Working => "The agent is working",
            Mark::Failed => "The agent stopped with an error",
            Mark::Done => "The agent is done, not read yet",
        });
        if let Some(said) = said {
            spoken.push_str(", ");
            spoken.push_str(&said.to_lowercase());
        }
        if coder_waits {
            spoken.push_str(", a developer agent waits for you");
        }
        self.number.set_tooltip_text(said);
        self.root
            .update_property(&[gtk::accessible::Property::Label(&spoken)]);

        // The app with the focused window always shows: it takes the last place if it would fold.
        let mut entries = entries;
        if let Some(at) = entries.iter().position(Entry::focused)
            && at >= SHOWN_APPS
        {
            let focused = entries.remove(at);
            entries.insert(SHOWN_APPS - 1, focused);
        }
        let (shown, folded) = entries.split_at(entries.len().min(SHOWN_APPS));
        let mut items = self.items.borrow_mut();
        items.retain(|item| {
            let keep = shown.iter().any(|e| item.is_of(e));
            if !keep {
                item.menu.unparent();
                self.apps.remove(&item.button);
            }
            keep
        });
        let mut previous: Option<gtk::Widget> = None;
        for entry in shown {
            let index = match items.iter().position(|item| item.is_of(entry)) {
                Some(index) => index,
                None => {
                    let item = Item::new(bar, entry);
                    self.apps.append(&item.button);
                    items.push(item);
                    items.len() - 1
                }
            };
            let item = &items[index];
            item.show(bar, entry);
            self.apps
                .reorder_child_after(&item.button, previous.as_ref());
            previous = Some(item.button.clone().upcast());
        }
        self.apps.set_visible(!shown.is_empty());

        self.more.set_visible(!folded.is_empty());
        set_class(&self.more, "away", folded.iter().any(Entry::hidden));
        let asks = |e: &Entry| e.hidden() && bar.tasks.wants_attention(e);
        set_class(&self.more, "asks", folded.iter().any(asks));
        self.more_label.set_label(&format!("+{}", folded.len()));
        let names: Vec<String> = folded.iter().map(spoken_name).collect();
        self.more.set_tooltip_text(Some(&names.join("\n")));
        self.more
            .update_property(&[gtk::accessible::Property::Label(&format!(
                "{} more: {}",
                folded.len(),
                names.join(", ")
            ))]);
        *self.folded.borrow_mut() = folded.to_vec();
        self.show_logos(bar, logos);
    }

    fn show_logos(&self, bar: &Rc<Bar>, all: Vec<Logo>) {
        let (shown, folded) = arranged(all.clone());
        let mut items = self.logos.borrow_mut();
        items.retain(|item| {
            let keep = shown.iter().any(|logo| logo.coder.pid == item.pid);
            if !keep {
                item.menu.unparent();
                self.coders.remove(&item.button);
            }
            keep
        });
        let mut previous: Option<gtk::Widget> = None;
        for logo in &shown {
            let known = items.iter().position(|item| item.pid == logo.coder.pid);
            let index = known.unwrap_or_else(|| {
                let item = LogoItem::new(bar, logo, self.id);
                self.coders.append(&item.button);
                items.push(item);
                items.len() - 1
            });
            let item = &items[index];
            item.show(bar, logo, self.id);
            self.coders
                .reorder_child_after(&item.button, previous.as_ref());
            previous = Some(item.button.clone().upcast());
        }
        self.coders.set_visible(!shown.is_empty());

        self.more_coders.set_visible(!folded.is_empty());
        set_class(&self.more_coders, "away", folded.iter().any(Logo::is_away));
        let calls = |logo: &Logo| logo.is_away() && asks(bar, logo);
        set_class(&self.more_coders, "asks", folded.iter().any(calls));
        self.more_coders_label
            .set_label(&format!("+{}", folded.len()));
        let names: Vec<String> = folded
            .iter()
            .map(|logo| format!("{}: {}", logo.coder.name, logo.coder.words()))
            .collect();
        self.more_coders.set_tooltip_text(Some(&names.join("\n")));
        let spoken = format!(
            "{} more developer agents: {}",
            folded.len(),
            names.join(", ")
        );
        self.more_coders
            .update_property(&[gtk::accessible::Property::Label(&spoken)]);
        let popover = self.more_coders.popover();
        if *self.all_logos.borrow() != all {
            *self.all_logos.borrow_mut() = all;
            // The list goes along while it is open, and closes with its button.
            match popover.filter(|popover| popover.is_visible()) {
                Some(popover) if folded.is_empty() => popover.popdown(),
                Some(popover) => {
                    fill_agents(&popover, &bar.tasks, self.id, &self.all_logos.borrow());
                }
                None => {}
            }
        }
    }
}

/// Whether the window of an agent wants attention for what its mark doesn't say already.
fn asks(bar: &Bar, logo: &Logo) -> bool {
    !logo.coder.sign.calls() && bar.tasks.is_urgent(logo)
}

/// Fills `popover` with the agents on `workspace`, the most pressing first: the logo, the name and the folder, and how
/// each stands.
fn fill_agents(popover: &gtk::Popover, tasks: &Rc<Tasks>, workspace: i64, logos: &[Logo]) {
    let mut logos = logos.to_vec();
    logos.sort_by_key(|logo| logo.coder.sign);
    let list = gtk::Box::new(Orientation::Vertical, 0);
    let title = label(&format!("Agents on workspace {workspace}"), &["heading"]);
    title.set_halign(Align::Start);
    list.append(&title);
    for logo in logos {
        let image = gtk::Image::from_icon_name(&agent_icon_name(&logo.coder.agent));
        image.set_pixel_size(LISTED_ICON);
        image.add_css_class("app-icon");
        let words = gtk::Box::new(Orientation::Vertical, 1);
        words.set_hexpand(true);
        words.set_valign(Align::Center);
        let name = label(&logo.coder.name, &["name"]);
        name.set_xalign(0.0);
        words.append(&name);
        let folder = logo.coder.folder();
        if let Some(folder) = &folder {
            let folder = label(folder, &["folder"]);
            folder.set_xalign(0.0);
            folder.set_ellipsize(gtk::pango::EllipsizeMode::Start);
            folder.set_max_width_chars(FOLDER_CHARS);
            words.append(&folder);
        }
        let stands = label(&logo.coder.lines(), &["stands", logo.coder.sign.class()]);
        stands.set_xalign(1.0);
        stands.set_justify(gtk::Justification::Right);
        let badge = Badge::of(logo.coder.sign, logo.coder.runs, LISTED_SIGN);
        let row = gtk::Box::new(Orientation::Horizontal, 10);
        row.append(&image);
        row.append(&words);
        row.append(&stands);
        row.append(badge.widget());
        let button = gtk::Button::new();
        button.add_css_class("menu-item");
        button.set_child(Some(&row));
        let mut spoken = logo.spoken(workspace);
        if let Some(folder) = &folder {
            spoken.push_str(&format!(", in {folder}"));
        }
        // It is labelled by its label children, which beat a label property.
        button.reset_relation(gtk::AccessibleRelation::LabelledBy);
        button.update_property(&[gtk::accessible::Property::Label(&spoken)]);
        let (menu, tasks) = (popover.downgrade(), Rc::downgrade(tasks));
        button.connect_clicked(move |_| {
            if let Some(menu) = menu.upgrade() {
                menu.popdown();
            }
            if let Some(tasks) = tasks.upgrade() {
                tasks.show_coder(&logo, workspace);
            }
        });
        list.append(&button);
    }
    popover.set_child(Some(&list));
}

impl LogoItem {
    fn new(bar: &Rc<Bar>, logo: &Logo, workspace: i64) -> LogoItem {
        let image: gtk::Image = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .build();
        image.set_pixel_size(ICON);
        let dot = gtk::Box::new(Orientation::Horizontal, 0);
        dot.add_css_class("attention");
        dot.set_halign(Align::End);
        dot.set_valign(Align::Start);
        let rule = gtk::Box::new(Orientation::Horizontal, 0);
        rule.add_css_class("rule");
        rule.set_halign(Align::Center);
        rule.set_valign(Align::End);
        let badge = Badge::new(sign::SIZE);
        badge.widget().set_halign(Align::End);
        badge.widget().set_valign(Align::End);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&image));
        for over in [
            rule.upcast_ref::<gtk::Widget>(),
            badge.widget().upcast_ref(),
            dot.upcast_ref(),
        ] {
            overlay.add_overlay(over);
        }
        let button = ToggleButton::new();
        button.add_css_class("task");
        button.add_css_class("coder");
        button.set_valign(Align::Center);
        button.set_focus_on_click(false);
        button.set_child(Some(&overlay));

        let logo = Rc::new(RefCell::new(logo.clone()));
        let tasks = Rc::downgrade(&bar.tasks);
        let current = logo.clone();
        button.connect_clicked(move |button| {
            let logo = current.borrow().clone();
            // As with an app: the check follows Hyprland.
            button.set_active(logo.focused());
            if let Some(tasks) = tasks.upgrade() {
                tasks.show_coder(&logo, workspace);
            }
        });

        let middle = gtk::GestureClick::new();
        middle.set_button(gdk::BUTTON_MIDDLE);
        let tasks = Rc::downgrade(&bar.tasks);
        let current = logo.clone();
        middle.connect_released(move |_, _, _, _| {
            let Some(tasks) = tasks.upgrade() else { return };
            let terminal = tasks.terminal_of(&current.borrow());
            if let Some(app) = terminal.and_then(|entry| entry.app) {
                tasks.launch(&app, false);
            }
        });
        button.add_controller(middle);

        let menu = gtk::Popover::new();
        menu.add_css_class("app-menu");
        menu.set_has_arrow(false);
        menu.set_parent(&button);
        bar.tasks.follow_menu(&menu);
        let secondary = gtk::GestureClick::new();
        secondary.set_button(gdk::BUTTON_SECONDARY);
        let weak = Rc::downgrade(bar);
        let current = logo.clone();
        let popover = menu.clone();
        secondary.connect_pressed(move |_, _, _, _| {
            let Some(bar) = weak.upgrade() else { return };
            let logo = current.borrow().clone();
            let heading = logo.coder.name.clone();
            let terminal = bar.tasks.terminal_of(&logo);
            let items = match terminal {
                Some(terminal) if !logo.is_closing() => {
                    app_menu(&bar.tasks, &terminal, ("Pin to Apps", "Unpin from Apps"))
                }
                _ => {
                    let tasks = Rc::downgrade(&bar.tasks);
                    let words = match logo.window {
                        Some(_) => "Bring it back".to_owned(),
                        None => format!("Go to workspace {workspace}"),
                    };
                    let show = MenuItem::new(words, "lucide-eye-symbolic", move || {
                        if let Some(tasks) = tasks.upgrade() {
                            tasks.show_coder(&logo, workspace);
                        }
                    });
                    vec![show]
                }
            };
            fill_menu(&popover, &heading, items);
            popover.set_position(bar.position.get().menus());
            popover.popup();
        });
        button.add_controller(secondary);

        let pid = logo.borrow().coder.pid;
        LogoItem {
            pid,
            logo,
            button,
            image,
            badge,
            dot,
            menu,
        }
    }

    fn show(&self, bar: &Bar, logo: &Logo, workspace: i64) {
        *self.logo.borrow_mut() = logo.clone();
        let icon = agent_icon_name(&logo.coder.agent);
        if self.image.icon_name().as_deref() != Some(&*icon) {
            self.image.set_icon_name(Some(&icon));
        }
        self.badge.set(Some(logo.coder.sign), logo.coder.runs);
        let (away, wants) = (logo.is_away(), asks(bar, logo));
        self.dot.set_visible(wants && !away);
        set_class(&self.button, "away", away);
        set_class(&self.button, "asks", wants && away);
        let focused = logo.focused();
        self.button.set_active(focused);
        set_class(&self.button, "acting", focused && bar.acting.get());

        let mut tooltip = format!("{} · {}", logo.coder.name, logo.coder.words());
        let title = logo.window.as_ref().map(|w| w.title.as_str());
        match title {
            Some(title) if !title.is_empty() => {
                tooltip.push('\n');
                tooltip.push_str(title);
            }
            Some(_) => {}
            None => tooltip.push_str("\nWhich window it is in isn't known"),
        }
        if wants {
            tooltip.push_str("\nWants your attention");
        }
        if away {
            tooltip.push_str(match logo.is_closing() {
                true => "\nClosed a moment ago: click to bring it back",
                false => "\nHidden: click to show it",
            });
        }
        self.button.set_tooltip_text(Some(&tooltip));
        self.button.update_property(&[
            gtk::accessible::Property::Label(&logo.spoken(workspace)),
            gtk::accessible::Property::Description(if wants { "wants attention" } else { "" }),
        ]);
    }
}

impl Item {
    fn new(bar: &Rc<Bar>, entry: &Entry) -> Item {
        let image: gtk::Image = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .build();
        image.set_pixel_size(ICON);
        let count = Label::new(None);
        count.add_css_class("count");
        count.set_halign(Align::End);
        count.set_valign(Align::End);
        let dot = gtk::Box::new(Orientation::Horizontal, 0);
        dot.add_css_class("attention");
        dot.set_halign(Align::End);
        dot.set_valign(Align::Start);
        // The short rule under the app with the focused window (drawn when the button is checked).
        let rule = gtk::Box::new(Orientation::Horizontal, 0);
        rule.add_css_class("rule");
        rule.set_halign(Align::Center);
        rule.set_valign(Align::End);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&image));
        overlay.add_overlay(&rule);
        overlay.add_overlay(&count);
        overlay.add_overlay(&dot);
        let button = ToggleButton::new();
        button.add_css_class("task");
        button.set_valign(Align::Center);
        button.set_focus_on_click(false);
        button.set_child(Some(&overlay));

        let (key, hidden) = (entry.key.clone(), entry.hidden());
        set_class(&button, "away", hidden);
        let entry = Rc::new(RefCell::new(entry.clone()));
        let tasks = Rc::downgrade(&bar.tasks);
        let current = entry.clone();
        button.connect_clicked(move |button| {
            let entry = current.borrow().clone();
            // The check follows Hyprland, not the click: put it back until Hyprland says.
            button.set_active(entry.focused());
            if let Some(tasks) = tasks.upgrade() {
                tasks.activate(&entry);
            }
        });

        let middle = gtk::GestureClick::new();
        middle.set_button(gdk::BUTTON_MIDDLE);
        let tasks = Rc::downgrade(&bar.tasks);
        let current = entry.clone();
        middle.connect_released(move |_, _, _, _| {
            if let (Some(tasks), Some(app)) = (tasks.upgrade(), current.borrow().app.clone()) {
                tasks.launch(&app, false);
            }
        });
        button.add_controller(middle);

        let menu = gtk::Popover::new();
        menu.add_css_class("app-menu");
        menu.set_has_arrow(false);
        menu.set_parent(&button);
        bar.tasks.follow_menu(&menu);
        let secondary = gtk::GestureClick::new();
        secondary.set_button(gdk::BUTTON_SECONDARY);
        let weak = Rc::downgrade(bar);
        let current = entry.clone();
        let popover = menu.clone();
        secondary.connect_pressed(move |_, _, _, _| {
            let Some(bar) = weak.upgrade() else { return };
            let entry = current.borrow().clone();
            let items = app_menu(&bar.tasks, &entry, ("Pin to Apps", "Unpin from Apps"));
            fill_menu(&popover, &entry.name, items);
            popover.set_position(bar.position.get().menus());
            popover.popup();
        });
        button.add_controller(secondary);

        Item {
            key,
            hidden,
            entry,
            button,
            image,
            count,
            dot,
            menu,
            icon: RefCell::new(None),
        }
    }

    /// Whether it stands for `entry`, as that was when it was last shown.
    fn is_of(&self, entry: &Entry) -> bool {
        self.key == entry.key && self.hidden == entry.hidden()
    }

    fn show(&self, bar: &Bar, entry: &Entry) {
        *self.entry.borrow_mut() = entry.clone();
        let icon = entry.app.as_ref().map(AppIcon::of);
        if *self.icon.borrow() != icon || self.image.storage_type() == gtk::ImageType::Empty {
            icon.clone().unwrap_or_default().show(&self.image);
            *self.icon.borrow_mut() = icon;
        }
        let windows = entry.windows.len();
        self.count.set_label(&windows.to_string());
        self.count.set_visible(windows > 1);
        let wants = bar.tasks.wants_attention(entry);
        self.dot.set_visible(wants && !self.hidden);
        set_class(&self.button, "asks", wants && self.hidden);
        let focused = entry.focused();
        self.button.set_active(focused);
        set_class(&self.button, "acting", focused && bar.acting.get());

        let (name, titles) = describe(entry);
        let mut tooltip = name.clone();
        for title in &titles {
            tooltip.push('\n');
            tooltip.push_str(title);
        }
        if wants {
            tooltip.push_str("\nWants your attention");
        }
        if self.hidden {
            tooltip.push_str("\nClick to show it");
        }
        self.button.set_tooltip_text(Some(&tooltip));
        let mut description = titles.join(", ");
        if wants {
            description.push_str("; wants attention");
        }
        self.button.update_property(&[
            gtk::accessible::Property::Label(&spoken_name(entry)),
            gtk::accessible::Property::Description(&description),
        ]);
    }
}

/// An app's name as it is spoken: `Terminal`, or `Terminal, hidden`.
fn spoken_name(entry: &Entry) -> String {
    match entry.hidden() {
        true => format!("{}, hidden", entry.name),
        false => entry.name.clone(),
    }
}

/// An app as its tooltip names it (`Terminal · 2 windows`, `Terminal · hidden`), and its windows' titles.
fn describe(entry: &Entry) -> (String, Vec<String>) {
    let name = match (entry.windows.len(), entry.hidden()) {
        (0 | 1, false) => entry.name.clone(),
        (0 | 1, true) => format!("{} · hidden", entry.name),
        (n, false) => format!("{} · {n} windows", entry.name),
        (n, true) => format!("{} · {n} hidden windows", entry.name),
    };
    let titles = entry
        .windows
        .iter()
        .map(|w| w.title.clone())
        .filter(|t| !t.is_empty())
        .collect();
    (name, titles)
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

/// Opens the settings. Hidden where they aren't installed.
fn settings_button(tasks: &Rc<Tasks>) -> gtk::Button {
    const SETTINGS: &str = "ai.skyarch.Settings.desktop";
    let button = skyarch_ui::icon_button("lucide-settings-symbolic", "Settings");
    button.add_css_class("end");
    button.set_visible(tasks.apps().by_id(SETTINGS).is_some());
    let tasks = tasks.clone();
    button.connect_clicked(move |_| {
        let settings = tasks.apps().by_id(SETTINGS).cloned();
        if let Some(settings) = settings {
            tasks.launch(&settings, false);
        }
    });
    button
}

fn label(text: &str, classes: &[&str]) -> Label {
    let label = Label::new(Some(text));
    for class in classes {
        label.add_css_class(class);
    }
    label
}

/// Shows the time now, and again at the start of each minute.
fn tick(clock: Label) {
    let Ok(now) = glib::DateTime::now_local() else {
        return;
    };
    if let Ok(text) = now.format("%a %-d %b · %H:%M") {
        clock.set_label(&text);
    }
    let left = (60.0 - now.seconds()).max(0.05);
    glib::timeout_add_local_once(Duration::from_secs_f64(left), move || {
        if clock.root().is_some() {
            tick(clock);
        }
    });
}
