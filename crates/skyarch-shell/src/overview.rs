//! The map of all workspaces: zoomed out over the whole screen, each workspace a small picture with its windows
//! where they are, and under it what the agents do there. Super+Tab opens and closes it, and so do three
//! fingers on the touchpad, drawn together and spread (config/hypr/skyarch.lua).
//!
//! From there the person goes to a workspace, takes a window to another one, stops an agent, or goes to where one
//! waits for them. It never answers for them: an approval has its card, over the windows it is about.
//!
//! It opens at once with what Hyprland says of the windows, each with its app's icon; the pictures come as the
//! daemon takes them (`taker.rs`). Only those of windows that an agent works in are taken again, each second. They
//! are kept nowhere but here, and go when it closes.
//!
//! While it is open the keyboard is its own, and nothing else of the shell's comes up: the approval's card, the
//! question for a picture and an answer wait until it has closed. What can't wait closes it: the password, an
//! approval that ends by itself, the lock screen. Nor does it open over those. An agent goes on behind it as on a
//! workspace that isn't shown: the daemon knows its layer by name (skyarchd/src/desktop.rs), and refuses the agent
//! every press on it.
//!
//! It is on the monitor in use, and has the workspaces of all monitors. The others go on showing theirs.

#[cfg(test)]
mod gallery;
mod map;
mod taker;
mod view;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_hypr::{Instance, Window};
use skyarch_settings::app_icon::AppIcon;

use self::map::{App, Desk, Works, bring, go, spaces};
use self::taker::Taker;
use self::view::{Act, Map};
use crate::password;
use crate::picture;
use crate::runs::Id;
use crate::tasks::{Tasks, dispatch};
use crate::wallpaper::Wallpapers;
use crate::watch::{Agent, Workspaces};

/// The daemon knows its layer by this.
const NAMESPACE: &str = "skyarch-overview";
/// Nothing counts so soon after it came up: a press then was meant for what it now covers, the person's or an
/// agent's.
const SETTLES: Duration = Duration::from_millis(300);
/// How often it looks again, for what Hyprland doesn't tell of and for the windows that agents work in.
const AGAIN: Duration = Duration::from_secs(1);

/// What the rest of the shell is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    Opens,
    /// It closed, and the person stays where they were, or goes to another workspace.
    Closed {
        stays: bool,
    },
    /// They go to the workspace with this number, where this request waits for their approval. Before `Closed`.
    Card(Id, i64),
}

type Told = Box<dyn Fn(News)>;

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
}

/// Whether the map is there: nothing else of the shell's comes up over it.
pub fn is_open() -> bool {
    OPEN.get()
}

pub struct Overview {
    app: Application,
    tasks: Rc<Tasks>,
    wallpapers: Rc<Wallpapers>,
    works: RefCell<Works>,
    /// An approval waits that ends by itself.
    timed: Cell<bool>,
    open: RefCell<Option<Open>>,
    told: RefCell<Option<Told>>,
}

/// While it is open.
struct Open {
    window: ApplicationWindow,
    map: Rc<Map>,
    taker: Taker,
    desk: Desk,
    /// The workspace the person was on as it opened, and is.
    here: i64,
    /// The monitor it is on.
    monitor: String,
    since: Instant,
}

impl Overview {
    pub fn new(app: &Application, tasks: &Rc<Tasks>, wallpapers: &Rc<Wallpapers>) -> Rc<Overview> {
        Rc::new(Overview {
            app: app.clone(),
            tasks: tasks.clone(),
            wallpapers: wallpapers.clone(),
            works: RefCell::default(),
            timed: Cell::default(),
            open: RefCell::default(),
            told: RefCell::default(),
        })
    }

    pub fn connect_news(&self, told: impl Fn(News) + 'static) {
        *self.told.borrow_mut() = Some(Box::new(told));
    }

    fn tell(&self, news: News) {
        if let Some(told) = self.told.borrow().as_ref() {
            told(news);
        }
    }

    pub fn toggle(self: &Rc<Self>) {
        if self.open.borrow().is_some() {
            self.close();
        } else {
            self.open();
        }
    }

    /// Opens it on the monitor in use, unless something is there that it mustn't cover.
    pub fn open(self: &Rc<Self>) {
        let taken = self.open.borrow().is_some() || self.timed.get();
        // A gesture on the touchpad comes from a locked screen too.
        if taken || password::is_up() || picture::is_veiled() || is_locked() {
            return;
        }
        let Some(desk) = Desk::read() else {
            eprintln!("skyarch-shell: Hyprland doesn't say which windows there are");
            return;
        };
        let on = desk.focused();
        let Some((on, scale)) = on.map(|monitor| (monitor.name.clone(), monitor.scale)) else {
            return;
        };
        let monitors = gdk::Display::default().map(|display| display.monitors());
        let monitor = monitors.and_then(|monitors| {
            let mut monitors = monitors.iter::<gdk::Monitor>().flatten();
            monitors.find(|monitor| monitor.connector().as_deref() == Some(on.as_str()))
        });
        let Some(monitor) = monitor else {
            return;
        };
        OPEN.set(true);
        self.tell(News::Opens);

        let weak = Rc::downgrade(self);
        let act = move |act| {
            if let Some(overview) = weak.upgrade() {
                overview.act(act);
            }
        };
        let wallpaper = self.wallpapers.picture(&monitor);
        let map = Map::new(monitor.geometry().width(), scale, wallpaper, act);
        let window = self.window(&monitor, &map);
        let (sender, taken) = async_channel::unbounded();
        *self.open.borrow_mut() = Some(Open {
            window: window.clone(),
            map: map.clone(),
            taker: Taker::start(sender),
            here: desk.here(),
            desk,
            monitor: on,
            since: Instant::now(),
        });
        self.show();
        window.present();
        map.choose_here();

        let weak = Rc::downgrade(&map);
        glib::spawn_future_local(async move {
            while let Ok(taken) = taken.recv().await {
                let Some(map) = weak.upgrade() else {
                    return;
                };
                map.picture(taken);
            }
        });
        let (weak, shown) = (Rc::downgrade(self), Rc::downgrade(&map));
        glib::timeout_add_local(AGAIN, move || {
            // It may have been closed and opened again.
            let Some((overview, map)) = weak.upgrade().zip(shown.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            overview.look_again();
            if let Some(open) = overview.open.borrow().as_ref() {
                open.taker.again(map.wanted(true));
            }
            glib::ControlFlow::Continue
        });
    }

    fn window(&self, monitor: &gdk::Monitor, map: &Rc<Map>) -> ApplicationWindow {
        let window = ApplicationWindow::new(&self.app);
        window.add_css_class("overview-window");
        window.set_title(Some("skyarch: all workspaces"));
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some(NAMESPACE));
        window.set_monitor(Some(monitor));
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_exclusive_zone(-1);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        window.set_child(Some(map.root()));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(map);
        keys.connect_key_pressed(move |_, key, _, held| {
            match weak.upgrade().is_some_and(|map| map.key(key, held)) {
                true => glib::Propagation::Stop,
                false => glib::Propagation::Proceed,
            }
        });
        window.add_controller(keys);
        window
    }

    /// Closes it: the person is where they were.
    pub fn close(&self) {
        self.shut(true);
    }

    /// Closes it for something else of the shell's that the person asked for: that comes up instead.
    pub fn make_room(&self) {
        self.shut(false);
    }

    fn shut(&self, stays: bool) {
        // With it go the pictures, and the thread that asks for them.
        let Some(open) = self.open.take() else {
            return;
        };
        OPEN.set(false);
        open.window.destroy();
        let mut works = self.works.borrow_mut();
        works.closed();
        if stays {
            works.visited(open.here, &open.desk.windows);
        }
        drop(works);
        self.tell(News::Closed { stays });
    }

    fn act(self: &Rc<Self>, act: Act) {
        let here = match self.open.borrow().as_ref() {
            Some(open) if act == Act::Leave || open.since.elapsed() >= SETTLES => open.here,
            _ => return,
        };
        let leave_for = |to: i64| {
            self.shut(to == here);
            if to != here {
                dispatch(&go(to));
            }
        };
        match act {
            Act::Leave => self.close(),
            Act::Go(to) => leave_for(to),
            Act::ShowCard(request, to) => {
                self.tell(News::Card(request, to));
                leave_for(to);
            }
            Act::Stop(request) => crate::watch::stop(request),
            Act::Bring(window, to) => {
                dispatch(&bring(window, to));
                self.look_again();
            }
        }
    }

    /// Shows what Hyprland has by now.
    fn look_again(&self) {
        if self.open.borrow().is_none() {
            return;
        }
        if let Some(desk) = Desk::read()
            && let Some(open) = self.open.borrow_mut().as_mut()
        {
            open.desk = desk;
        }
        self.show();
    }

    fn show(&self) {
        let open = self.open.borrow();
        let Some(open) = open.as_ref() else {
            return;
        };
        let works = self.works.borrow();
        let apps = self.tasks.apps();
        let app = |window: &Window| match apps.for_window(&window.class) {
            Some(app) => App {
                name: app.name.clone(),
                icon: AppIcon::of(app),
            },
            None => App {
                name: window.class.clone(),
                icon: AppIcon::default(),
            },
        };
        open.map
            .show(spaces(&open.desk, works.list(), app), works.counts());
        for (window, size) in open.map.wanted(false) {
            open.taker.first(window, size);
        }
    }

    /// The person went to another workspace, or one came or went.
    pub fn show_workspaces(&self, workspaces: &Workspaces) {
        let shown = workspaces.monitors.get(&workspaces.focused);
        let here = shown.map(|monitor| monitor.active);
        let gone = match self.open.borrow().as_ref() {
            // Closed, what ended here is seen.
            None => {
                self.visit(here);
                return;
            }
            Some(open) => {
                here != Some(open.here) || !workspaces.monitors.contains_key(&open.monitor)
            }
        };
        if gone {
            self.shut(false);
            self.visit(here);
        } else {
            self.look_again();
        }
    }

    fn visit(&self, here: Option<i64>) {
        if let Some(here) = here {
            let windows = self.tasks.windows();
            self.works.borrow_mut().visited(here, &windows);
        }
    }

    /// Windows opened, closed or moved.
    pub fn windows_changed(&self) {
        self.look_again();
    }

    /// The agents came on: `step` gives what a request does, in words, where its chat knows; `workspaces` where
    /// the person is.
    pub fn show_agent(
        &self,
        agent: &Agent,
        workspaces: Option<&Workspaces>,
        step: impl Fn(Id) -> Option<String>,
    ) {
        self.works.borrow_mut().told(agent, step);
        self.timed.set(agent.approvals.iter().any(|a| a.timed));
        if self.timed.get() {
            self.close();
        }
        if self.open.borrow().is_some() {
            self.show();
        } else {
            let focused = workspaces.and_then(|w| w.monitors.get(&w.focused));
            self.visit(focused.map(|monitor| monitor.active));
        }
    }
}

/// Whether the screen is locked. Not known, the map isn't opened.
pub fn is_locked() -> bool {
    Instance::find()
        .and_then(|hyprland| hyprland.locked())
        .unwrap_or(true)
}
