//! skyarch-shell: the skyarch desktop shell, in GTK 4: the bar on every monitor (and the dock, if
//! it is on), and the conversation with the agent (docs/architecture.md, Shell toolkit). Started
//! with the graphical session by systemd (`skyarch-shell.service`).
//!
//! The running shell is `ai.skyarch.Shell` on the session bus, a GApplication: its actions
//! (`toggle-conversation`, `toggle-develop`, `write-skill`, `change-skyarch`, `toggle-apps`, `toggle-status`, `toggle-load`, `toggle-overview`, `open-overview`,
//! `close-overview`, `show-settings`, `show-setup`, `show-install`) can be activated
//! over `org.freedesktop.Application`, which is what `skyarch-shell --conversation`, `--apps`,
//! `--status`, `--overview`, `--models`, `--setup`, `--install`, `--approve` and `--deny` do, for
//! Hyprland's key bindings and the Apps menu.
//!
//! Its settings are the GSettings schema `ai.skyarch.Shell` (config/glib-2.0): where the bar is
//! (`bar-position`, top or bottom), whether the dock shows (`dock`, off by default), whether the
//! shell draws the wallpaper (`wallpaper`, on) and whose night sky it shows (`sky-city`, empty for
//! the system timezone's city), and whether other apps look like skyarch's windows (`app-look`,
//! on), whether the agent's own pointer shows where it acts (`agent-pointer`, on), and whether the hand
//! shows over what can be clicked in all programs' windows (`hand-everywhere`, on; crates/skyarch-hand).
//! It makes the desktop's icon theme of the sets of icons chosen for the light and the dark theme (`icons-light`,
//! `icons-dark`; crates/skyarch-icons).
//! It follows their changes; without the schema installed it keeps the defaults.

mod apart;
mod approval;
mod bar;
mod closing;
mod coders;
mod conversation;
mod cover;
mod dock;
mod drops;
mod fits;
mod icons;
mod launcher;
mod level;
mod load;
mod lock_look;
mod login;
mod login_look;
mod notes;
mod onboarding;
mod overview;
mod password;
mod picture;
mod pointer;
mod power;
mod question;
mod runs;
mod screenshot;
mod shelf;
mod shortcuts;
mod sign;
mod start;
mod status;
mod tasks;
mod uptime;
mod usage;
mod voice;
mod wallpaper;
mod watch;
mod waves;

use std::cell::RefCell;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Application, gdk, gio, glib};
use skyarch_apps::coding::Aim;
use skyarch_apps::{Apps, LINK_OPENER, types};
use skyarch_pages::later;
use skyarch_setup::first::SetupPage;
use skyarch_setup::flow::Page;
use skyarch_setup::tour::Surface;
use skyarch_skills::SkillKind;
use skyarch_system::accent;
use skyarch_system::look::Look;
use skyarch_system::theme::Themes;
use zbus::zvariant::Value;

use crate::approval::Prompt;
use crate::bar::{Bar, Position};
use crate::conversation::{Conversation, Marks};
use crate::cover::{Goes, Over, Screen};
use crate::dock::Docks;
use crate::drops::Drops;
use crate::lock_look::LockLook;
use crate::notes::Notes;
use crate::onboarding::{Desk, Onboarding};
use crate::overview::{News, Overview};
use crate::password::Password;
use crate::picture::Pictures;
use crate::power::Power;
use crate::question::Asker;
use crate::screenshot::Screenshots;
use crate::tasks::Tasks;
use crate::voice::Voice;
use crate::wallpaper::Wallpapers;
use crate::watch::{Agent, Heard, Request, Update, Workspaces};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const APP_ID: &str = "ai.skyarch.Shell";
const APP_PATH: &str = "/ai/skyarch/Shell";
const THEME: &str = concat!(
    include_str!("theme.css"),
    include_str!("status/status.css"),
    include_str!("power/power.css"),
    include_str!("load/load.css"),
    include_str!("notes/notes.css")
);

/// Whether the desktop is dark, as it is where nothing is said: the sky's, which would light up the
/// whole screen until the portal answers.
pub fn is_dark() -> bool {
    skyarch_settings::logo::scheme().is_none_or(|scheme| scheme != "light")
}

/// Puts the look on the default display: once, after GTK is initialised.
fn dress() -> skyarch_ui::Theme {
    let theme = skyarch_ui::Theme::install(&format!(
        "{}{}{THEME}",
        skyarch_settings::STYLE,
        skyarch_pages::STYLE
    ));
    skyarch_settings::logo::use_own_pictures();
    skyarch_settings::logo::follow_scheme();
    theme
}

fn main() -> ExitCode {
    skyarch_own::hand_over("skyarch-shell");
    match std::env::args().nth(1).as_deref() {
        Some("--version" | "-V") => {
            println!("skyarch-shell {VERSION}");
            return ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            println!(
                "skyarch-shell {VERSION}: the skyarch desktop shell\n\n\
                 Usage: skyarch-shell [--conversation | --develop | --apps | --status | --load | --overview[=open|=close] | \
                 --models | --setup[=PAGE] | --install | --level=WHAT | --approve | --deny | --question | --version | --help]\n\n\
                 Shows the bar (and the dock, if on) on every monitor until stopped. Normally \
                 started by systemd (skyarch-shell.service).\n\n\
                 --conversation  shows or hides the conversation of the shell that runs\n\
                 --develop       shows it with its field for a developer agent, or has that ask again\n\
                 --apps          opens or closes the Apps menu on the monitor in use\n\
                 --status        opens or closes the list of the status icons and background apps\n\
                 --load          opens or closes what the models take of the computer: memory and processor
                 --overview      opens or closes the map of all workspaces; =open and =close only that\n\
                 --models        opens the settings at the agents: install them, sign in, choose models\n\
                 --setup[=PAGE]  opens Set up skyarch, on one of its pages: network, agents, model, \
                 speech, voice, safety, shortcuts, graphics, ready\n\
                 --install       opens Install skyarch, on the live medium\n\
                 --level=WHAT    shows for a moment how loud or bright it is: volume, microphone, \
                 brightness, keyboard-light\n\
                 --approve       approves the action the approval card shows, as a key press\n\
                 --deny          denies it\n\
                 --question      gives the keyboard to the agent's question, to answer it there"
            );
            return ExitCode::SUCCESS;
        }
        Some("--conversation") => return activate_action("toggle-conversation", None),
        Some("--develop") => return activate_action("toggle-develop", None),
        Some("--apps") => return activate_action("toggle-apps", None),
        Some("--status") => return activate_action("toggle-status", None),
        Some("--load") => return activate_action("toggle-load", None),
        Some("--overview") => return activate_action("toggle-overview", None),
        Some("--overview=open") => return activate_action("open-overview", None),
        Some("--overview=close") => return activate_action("close-overview", None),
        Some("--models") => return activate_action("show-settings", Some("agents".into())),
        Some("--install") => return activate_action("show-install", None),
        Some("--setup") => return activate_action("show-setup", Some("".into())),
        Some(setup) if setup.starts_with("--setup=") => {
            let page = setup.trim_start_matches("--setup=");
            if SetupPage::parse(page).is_none() {
                let pages: Vec<&str> = SetupPage::ALL.iter().map(|page| page.id()).collect();
                eprintln!(
                    "skyarch-shell: no page {page:?} in the setup; there are {}",
                    pages.join(", ")
                );
                return ExitCode::from(2);
            }
            return activate_action("show-setup", Some(page.into()));
        }
        Some(what) if what.starts_with("--level=") => {
            let what = what.trim_start_matches("--level=");
            if level::Kind::parse(what).is_none() {
                let all = level::Kind::ALL.map(|(name, _)| name).join(", ");
                eprintln!("skyarch-shell: no level {what:?}; there are {all}");
                return ExitCode::from(2);
            }
            return activate_action("show-level", Some(what.into()));
        }
        Some("--approve") => return answer(true),
        Some("--deny") => return answer(false),
        // It answers nothing: any program can run this.
        Some("--question") => return activate_action("answer-question", None),
        Some(other) => {
            eprintln!("skyarch-shell: unknown argument {other:?}; see --help");
            return ExitCode::from(2);
        }
        None => {}
    }
    // The class of any window the application doesn't know of, such as a question over another one:
    // Hyprland's rules and skyarchd, which keeps the agent out of the shell's windows, go by it.
    glib::set_prgname(Some(APP_ID));
    let app = Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| {
        // Without a display, `activate` says so.
        if gdk::Display::default().is_some() {
            dress();
        }
    });
    app.connect_activate(activate);
    if app.run_with_args::<&str>(&[]) == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// What every bar shows, kept for bars made later (a monitor plugged in).
#[derive(Debug, Default)]
struct Shown {
    workspaces: Option<Workspaces>,
    agent: Agent,
    voice: Voice,
}

/// The monitor that the person uses, if Hyprland says which.
fn monitor_in_use(shown: &Shown, monitors: &gio::ListModel) -> Option<gdk::Monitor> {
    let focused = &shown.workspaces.as_ref()?.focused;
    let mut monitors = monitors.iter::<gdk::Monitor>().flatten();
    monitors.find(|monitor| monitor.connector().is_some_and(|c| c == focused.as_str()))
}

/// The shell's settings, if their schema is installed.
fn settings() -> Option<gio::Settings> {
    let installed = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup(APP_ID, true))
        .is_some();
    if !installed {
        eprintln!(
            "skyarch-shell: the {APP_ID} settings schema isn't installed; using the defaults"
        );
        return None;
    }
    Some(gio::Settings::new(APP_ID))
}

/// Whether the installed schema has `key`: one older than the shell lacks the newer keys, and
/// reading a key that isn't there aborts the program.
fn has_key(settings: &gio::Settings, key: &str) -> bool {
    settings
        .settings_schema()
        .is_some_and(|schema| schema.has_key(key))
}

/// Has libadwaita's apps look like skyarch's windows, or no longer.
fn dress_apps(on: bool) {
    if let Some(Err(e)) = Look::here().map(|look| look.set(on)) {
        eprintln!("skyarch-shell: the look of apps stays as it is: {e}");
    }
}

/// Keeps skyarch's link opener before the browser in the person's list of default apps, for as long as the
/// shell runs. Another program that sets a browser there writes that one alone. The opener goes back only once
/// the list has been still for a while: `xdg-settings` writes it several times and looks each time whether
/// what it wrote is there, and if not puts back what was.
fn keep_link_opener() {
    const STILL: Duration = Duration::from_secs(3);
    fn put() {
        // Its entry isn't there in a build without it: the list then has nothing to name.
        if Apps::load().by_id(LINK_OPENER).is_some()
            && let Err(e) = types::open_links_here()
        {
            eprintln!("skyarch-shell: links open wherever the browser is: {e}");
        }
    }
    put();
    let list = gio::File::for_path(glib::user_config_dir().join("mimeapps.list"));
    let watch = match list.monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
    {
        Ok(watch) => watch,
        Err(e) => return eprintln!("skyarch-shell: the default apps aren't followed: {e}"),
    };
    let waiting: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    watch.connect_changed(move |_, _, _, _| {
        if let Some(before) = waiting.take() {
            before.remove();
        }
        let done = waiting.clone();
        let next = glib::timeout_add_local_once(STILL, move || {
            done.take();
            put();
        });
        waiting.replace(Some(next));
    });
    // It follows the list for as long as it is there.
    std::mem::forget(watch);
}

/// Tells other apps the accent, for as long as the shell runs.
fn tell_accent() {
    const INTERFACE: &str = "org.gnome.desktop.interface";
    const KEY: &str = "accent-color";
    let schema = gio::SettingsSchemaSource::default().and_then(|all| all.lookup(INTERFACE, true));
    if !schema.is_some_and(|schema| schema.has_key(KEY)) {
        return;
    }
    let interface = gio::Settings::new(INTERFACE);
    let told = match accent::Told::start(&interface.string(KEY)) {
        Ok(told) => told,
        Err(e) => return eprintln!("skyarch-shell: other apps aren't told the accent: {e}"),
    };
    interface.connect_changed(Some(KEY), move |interface, _| {
        if let Err(e) = told.change(&interface.string(KEY)) {
            eprintln!("skyarch-shell: other apps aren't told the new accent: {e}");
        }
    });
    // Its signals are what follow the setting.
    std::mem::forget(interface);
}

/// Keeps the theme of GTK 3's programs, such as the file dialog, in step with dark and light, the accent and
/// whether apps have skyarch's look, for as long as the shell runs: whoever changes them, and in open windows.
fn dress_gtk3(shell: Option<&gio::Settings>) {
    const INTERFACE: &str = "org.gnome.desktop.interface";
    const THEME: &str = "gtk-theme";
    const FOLLOWED: [&str; 2] = ["color-scheme", "accent-color"];
    let schema = gio::SettingsSchemaSource::default().and_then(|all| all.lookup(INTERFACE, true));
    if !schema.is_some_and(|s| s.has_key(THEME) && FOLLOWED.iter().all(|key| s.has_key(key))) {
        return;
    }
    let interface = gio::Settings::new(INTERFACE);
    let shell = shell.filter(|s| has_key(s, "app-look")).cloned();
    let dress = {
        let (interface, shell) = (interface.clone(), shell.clone());
        move || {
            let look = shell.as_ref().is_none_or(|shell| shell.boolean("app-look"));
            let [scheme, accent] = FOLLOWED.map(|key| interface.string(key));
            let chosen = interface.user_value(THEME);
            let chosen = chosen.as_ref().and_then(|value| value.str());
            let name = Themes::name(&scheme, &accent, look);
            let Some(name) = Themes::here().wanted(chosen, name) else {
                return;
            };
            if interface.string(THEME) == name {
                return;
            }
            // Back at the default nothing of skyarch's stays in the person's settings.
            let default = interface.default_value(THEME);
            if default.as_ref().and_then(|value| value.str()) == Some(name.as_str()) {
                interface.reset(THEME);
            } else if let Err(e) = interface.set_string(THEME, &name) {
                eprintln!("skyarch-shell: GTK 3's programs keep their look: {e}");
            }
        }
    };
    dress();
    for key in FOLLOWED {
        let dress = dress.clone();
        interface.connect_changed(Some(key), move |_, _| dress());
    }
    if let Some(shell) = &shell {
        shell.connect_changed(Some("app-look"), move |_, _| dress());
    }
    // Its signals are what follow the settings; the shell's own are kept where they are made.
    std::mem::forget(interface);
}

/// Activates an action of the running shell, as Hyprland's key bindings do.
fn activate_action(action: &str, parameter: Option<Value<'_>>) -> ExitCode {
    let toggled = zbus::blocking::Connection::session().and_then(|connection| {
        let parameters: Vec<Value<'_>> = parameter.into_iter().collect();
        let hints: std::collections::HashMap<&str, Value<'_>> = std::collections::HashMap::new();
        connection.call_method(
            Some(APP_ID),
            APP_PATH,
            Some("org.freedesktop.Application"),
            "ActivateAction",
            &(action, parameters, hints),
        )
    });
    match toggled {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("skyarch-shell: the shell didn't take it (is it running?): {e}");
            ExitCode::FAILURE
        }
    }
}

/// The actions for the keys that a shell from before had, which any program could activate; and those of this one, which
/// count only with a daemon from before.
const OLD_ANSWERS: [&str; 2] = ["approve", "deny"];
const ANSWERS: [&str; 2] = ["key-approve", "key-deny"];

/// Answers the approval shown with the key press that started this process, saying when that was:
/// on a busy machine it may reach the shell when another card is up. The daemon passes it on, and only from what
/// Hyprland started. After an update the shell or the daemon that runs may still be the one from before: each is told in
/// the way it knows. Where neither works the user is told, on the screen.
fn answer(approve: bool) -> ExitCode {
    let pressed = match uptime::started() {
        Ok(started) => started.as_millis() as u64,
        Err(e) => {
            eprintln!("skyarch-shell: when the key was pressed can't be told: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (before, by_old) = match approve {
        true => (OLD_ANSWERS[0], ANSWERS[0]),
        false => (OLD_ANSWERS[1], ANSWERS[1]),
    };
    if watch::shell_has(before) {
        return activate_action(before, Some(pressed.into()));
    }
    let done = match watch::press(approve, pressed) {
        Ok(()) => return ExitCode::SUCCESS,
        // The daemon is from before.
        Err(e) if watch::is_unknown(&e) => activate_action(by_old, Some(pressed.into())),
        Err(e) => {
            eprintln!("skyarch-shell: the agent didn't take it (is it running?): {e}");
            ExitCode::FAILURE
        }
    };
    if done != ExitCode::SUCCESS
        && let Ok(hyprland) = skyarch_hypr::Instance::find()
    {
        const SAYS: &str = "The key wasn't taken. Answer with the buttons on the card.";
        let _ = hyprland.request(&format!("notify 3 8000 0 {SAYS}"));
    }
    done
}

fn activate(app: &Application) {
    // Once: a second activation (the shell started again by hand) finds it all there.
    if !app.windows().is_empty() {
        return;
    }
    // The shell runs while the session does, with or without monitors.
    std::mem::forget(app.hold());
    let Some(display) = gdk::Display::default() else {
        eprintln!("skyarch-shell: no display");
        return;
    };
    let bars: Rc<RefCell<Vec<Rc<Bar>>>> = Rc::default();
    // What the agent's chats do on each workspace, for the bars of now and later.
    let marks: Rc<RefCell<Marks>> = Rc::default();
    let shown: Rc<RefCell<Shown>> = Rc::default();
    let tasks = Tasks::new();
    let docks = Docks::new(app, &tasks);
    let settings = settings();
    // What programs tell the person.
    let notes = Notes::new(
        app,
        &tasks,
        settings.clone().filter(|s| has_key(s, notes::QUIET)),
    );
    let status = status::Status::new(&tasks, &notes);
    let power = Power::new(app, &tasks);
    let city = settings
        .as_ref()
        .filter(|s| has_key(s, "sky-city"))
        .map_or_else(String::new, |s| s.string("sky-city").to_string());
    let wallpapers = Wallpapers::new(app, &city);
    let lock_look = LockLook::start(&display, &city);
    let position = move |settings: &Option<gio::Settings>| {
        settings.as_ref().map_or(Position::Top, |s| {
            Position::parse(&s.string("bar-position"))
        })
    };
    let dock_on =
        |settings: &Option<gio::Settings>| settings.as_ref().is_some_and(|s| s.boolean("dock"));
    let wallpaper_on = |settings: &Option<gio::Settings>| {
        settings
            .as_ref()
            .is_none_or(|s| !has_key(s, "wallpaper") || s.boolean("wallpaper"))
    };

    let monitors = display.monitors();
    let place = {
        let app = app.clone();
        let bars = bars.clone();
        let shown = shown.clone();
        let marks = marks.clone();
        let tasks = tasks.clone();
        let docks = docks.clone();
        let wallpapers = wallpapers.clone();
        let settings = settings.clone();
        let power = power.clone();
        power.set_position(position(&settings));
        move |monitors: &gio::ListModel| {
            if wallpaper_on(&settings) {
                wallpapers.place(monitors);
            }
            if dock_on(&settings) {
                docks.place(monitors);
            }
            for bar in bars.borrow_mut().drain(..) {
                bar.close();
            }
            for monitor in monitors.iter::<gdk::Monitor>().flatten() {
                let bar = Bar::new(&app, &monitor, &tasks, &status, &power, position(&settings));
                let shown = shown.borrow();
                bar.show_marks(&marks.borrow());
                if let Some(workspaces) = &shown.workspaces {
                    bar.show_workspaces(workspaces);
                } else {
                    bar.show_tasks();
                }
                bar.show_agent(&shown.agent);
                bar.voice().show(&shown.voice);
                bars.borrow_mut().push(bar);
            }
        }
    };
    place(&monitors);
    monitors.connect_items_changed(move |monitors, _, _, _| place(monitors));

    // Every change to the apps and windows reaches the bars and the dock.
    {
        let bars = bars.clone();
        let docks = docks.clone();
        tasks.connect_changed(move || {
            for bar in bars.borrow().iter() {
                bar.show_tasks();
            }
            docks.refresh();
        });
    }
    if let Some(settings) = &settings {
        let bars = bars.clone();
        let power = power.clone();
        settings.connect_changed(Some("bar-position"), move |settings, _| {
            let position = Position::parse(&settings.string("bar-position"));
            power.set_position(position);
            for bar in bars.borrow().iter() {
                bar.set_position(position);
            }
        });
        let docks = docks.clone();
        let monitors = monitors.clone();
        settings.connect_changed(Some("dock"), move |settings, _| {
            if settings.boolean("dock") {
                docks.place(&monitors);
            } else {
                docks.remove();
            }
        });
    }
    if let Some(settings) = &settings {
        let shown = wallpapers.clone();
        let monitors = monitors.clone();
        settings.connect_changed(Some("wallpaper"), move |settings, _| {
            if settings.boolean("wallpaper") {
                shown.place(&monitors);
            } else {
                shown.remove();
            }
        });
        let wallpapers = wallpapers.clone();
        let lock_look = lock_look.clone();
        settings.connect_changed(Some("sky-city"), move |settings, _| {
            wallpapers.set_city(&settings.string("sky-city"));
            if let Some(look) = &lock_look {
                look.set_city(&settings.string("sky-city"));
            }
        });
    }
    if let Some(settings) = settings.as_ref().filter(|s| has_key(s, "app-look")) {
        dress_apps(settings.boolean("app-look"));
        settings.connect_changed(Some("app-look"), |settings, _| {
            dress_apps(settings.boolean("app-look"));
        });
    }
    let pointers = pointer::Pointers::new(app);
    if let Some(settings) = settings.as_ref().filter(|s| has_key(s, "agent-pointer")) {
        pointers.set_on(settings.boolean("agent-pointer"));
        let pointers = pointers.clone();
        settings.connect_changed(Some("agent-pointer"), move |settings, _| {
            pointers.set_on(settings.boolean("agent-pointer"));
        });
    }
    let hand = skyarch_hand::Hand::new();
    match settings.as_ref().filter(|s| has_key(s, "hand-everywhere")) {
        Some(settings) => {
            hand.set_on(settings.boolean("hand-everywhere"));
            settings.connect_changed(Some("hand-everywhere"), move |settings, _| {
                hand.set_on(settings.boolean("hand-everywhere"));
            });
        }
        None => hand.set_on(true),
    }
    tell_accent();
    dress_gtk3(settings.as_ref());
    login_look::leave();
    icons::follow(settings.as_ref());
    let drops = Drops::start();
    keep_link_opener();
    // What the user takes pictures of the screen with.
    let kept = settings.clone().filter(|s| has_key(s, "screenshot-kind"));
    let screenshots = Screenshots::new(app, &tasks, kept);
    {
        let screenshots = screenshots.clone();
        tasks.connect_screenshot(move || screenshots.from_menu());
    }
    let kept_settings = settings.clone();
    // The settings object goes on living: its signals are what follow the changes.
    std::mem::forget(settings);

    // Asks for the password when a program needs it.
    let password = Password::start(app);

    // The map of all workspaces. What else is asked for by a key has it go first, or would come up behind it.
    let overview = Overview::new(app, &tasks, &wallpapers);
    type Does = fn(&Rc<Overview>);
    let does: [(&str, Does); 3] = [
        ("toggle-overview", Overview::toggle),
        ("open-overview", Overview::open),
        ("close-overview", |overview| overview.close()),
    ];
    for (name, does) in does {
        let action = gio::SimpleAction::new(name, None);
        let overview = overview.clone();
        action.connect_activate(move |_, _| does(&overview));
        app.add_action(&action);
    }
    let before = |other: &gio::SimpleAction| {
        let overview = overview.clone();
        other.connect_activate(move |_, _| overview.make_room());
    };

    // The Apps menu, the status list and what the models take, from the keyboard open on the monitor in use.
    let apps = gio::SimpleAction::new("toggle-apps", None);
    let end = gio::SimpleAction::new("toggle-status", None);
    let load = gio::SimpleAction::new("toggle-load", None);
    let toggles: [(_, fn(&Bar)); 3] = [
        (&apps, Bar::toggle_apps),
        (&end, Bar::toggle_status),
        (&load, Bar::toggle_load),
    ];
    for (action, toggle) in toggles {
        before(action);
        let bars = bars.clone();
        let shown = shown.clone();
        action.connect_activate(move |_, _| {
            let focused = shown
                .borrow()
                .workspaces
                .as_ref()
                .map(|w| w.focused.clone())
                .unwrap_or_default();
            let bars = bars.borrow();
            let bar = bars
                .iter()
                .find(|bar| bar.connector() == focused)
                .or(bars.first());
            if let Some(bar) = bar {
                toggle(bar);
            }
        });
        app.add_action(action);
    }

    let (sender, updates) = async_channel::unbounded();
    let conversation = Conversation::new(app, sender.clone(), tasks.clone());
    {
        let bars = bars.clone();
        let marks = marks.clone();
        conversation.connect_marks(move |now| {
            *marks.borrow_mut() = now.clone();
            for bar in bars.borrow().iter() {
                bar.show_marks(now);
            }
        });
    }
    // The second only shows a field: what is typed there, the person sends.
    let toggles = ["toggle-conversation", "toggle-develop"].map(|name| {
        let toggle = gio::SimpleAction::new(name, None);
        before(&toggle);
        let (conversation, bars) = (conversation.clone(), bars.clone());
        toggle.connect_activate(move |_, _| {
            // Both would have the keyboard.
            for bar in bars.borrow().iter() {
                bar.close_apps();
            }
            match name {
                "toggle-develop" => conversation.toggle_develop(),
                _ => conversation.toggle(),
            }
        });
        app.add_action(&toggle);
        toggle
    });
    // As it, for skyarch itself: the settings and a pinned chat lead here.
    let change = gio::SimpleAction::new(conversation::CHANGE_SKYARCH, None);
    before(&change);
    {
        let (conversation, bars) = (conversation.clone(), bars.clone());
        change.connect_activate(move |_, _| {
            for bar in bars.borrow().iter() {
                bar.close_apps();
            }
            conversation.develop_for(Aim::Skyarch);
        });
    }
    app.add_action(&change);
    // And for a skill: `workflow` for a new one of that kind, `workflow/news` to change that one.
    let write_skill =
        gio::SimpleAction::new(conversation::WRITE_SKILL, Some(glib::VariantTy::STRING));
    before(&write_skill);
    {
        let (conversation, bars) = (conversation.clone(), bars.clone());
        write_skill.connect_activate(move |_, which| {
            let which = which.and_then(|which| which.str()).unwrap_or_default();
            let (kind, id) = match which.split_once('/') {
                Some((kind, id)) => (kind, Some(id)),
                None => (which, None),
            };
            let mut kinds = SkillKind::ALL.into_iter();
            let Some(kind) = kinds.find(|one| one.to_string() == kind) else {
                return;
            };
            for bar in bars.borrow().iter() {
                bar.close_apps();
            }
            match id {
                None => conversation.develop_for(Aim::Skill(kind)),
                // Any program can ask for it: one that isn't there is nothing to change.
                Some(id) => {
                    let found = skyarch_skills::find();
                    if found.get(id).is_some_and(|skill| skill.kind == kind) {
                        conversation.change_skill(kind, id);
                    }
                }
            }
        });
    }
    app.add_action(&write_skill);
    let draw_icons =
        gio::SimpleAction::new(conversation::DRAW_ICONS, Some(glib::VariantTy::STRING));
    before(&draw_icons);
    {
        let (conversation, bars) = (conversation.clone(), bars.clone());
        draw_icons.connect_activate(move |_, words| {
            for bar in bars.borrow().iter() {
                bar.close_apps();
            }
            conversation.draws_icons(words.and_then(|words| words.str()).unwrap_or_default());
        });
    }
    app.add_action(&draw_icons);
    let closing = closing::Closing::new(app, &tasks);
    let login = login::Login::new(app, &power);
    notes::updates::start(&notes, &power);
    let level = level::Level::new(app);
    let show_level = gio::SimpleAction::new("show-level", Some(glib::VariantTy::STRING));
    show_level.connect_activate(move |_, what| {
        let what = what.and_then(|what| what.str());
        if let Some(kind) = what.and_then(level::Kind::parse) {
            level.show(kind);
        }
    });
    app.add_action(&show_level);
    // A page of the settings, and what is on it: `agents codex`.
    let show_settings = gio::SimpleAction::new("show-settings", Some(glib::VariantTy::STRING));
    before(&show_settings);
    show_settings.connect_activate(move |_, page| {
        if let Some(page) = page.and_then(|page| page.str()) {
            tasks::open_settings(page);
        }
    });
    app.add_action(&show_settings);
    let onboarding = {
        let conversation = conversation.clone();
        // What the tour of the shortcuts sees of the rest, and closes of it.
        let (card, map, menus) = (conversation.clone(), overview.clone(), bars.clone());
        let (shown, monitors) = (shown.clone(), display.monitors());
        let kept = kept_settings;
        let desk = move || {
            let (opened, open_menus) = (card.clone(), menus.clone());
            let (card, map, menus) = (card.clone(), map.clone(), menus.clone());
            let (shown, monitors, kept) = (shown.clone(), monitors.clone(), kept.clone());
            Desk {
                open: Box::new(move || {
                    if overview::is_open() {
                        Some(Surface::Map)
                    } else if open_menus.borrow().iter().any(|bar| bar.is_apps_open()) {
                        Some(Surface::Apps)
                    } else {
                        opened.is_up().then_some(Surface::Card)
                    }
                }),
                clear: Box::new(move || {
                    map.close();
                    card.make_room();
                    for bar in menus.borrow().iter() {
                        bar.close_apps();
                    }
                }),
                monitor: Box::new(move || monitor_in_use(&shown.borrow(), &monitors)),
                bar_below: Box::new(move || position(&kept) == Position::Bottom),
            }
        };
        let offers = move |words: &str, act| conversation.offer(words, act);
        Onboarding::new(app, offers, desk)
    };
    let show_setup = gio::SimpleAction::new("show-setup", Some(glib::VariantTy::STRING));
    before(&show_setup);
    {
        let onboarding = onboarding.clone();
        show_setup.connect_activate(move |_, page| {
            let page = page.and_then(|page| page.str()).and_then(SetupPage::parse);
            onboarding.open_setup(page.as_slice());
        });
    }
    app.add_action(&show_setup);
    let show_install = gio::SimpleAction::new("show-install", None);
    before(&show_install);
    {
        let onboarding = onboarding.clone();
        show_install.connect_activate(move |_, _| onboarding.open_install());
    }
    app.add_action(&show_install);
    // Each brings up something else to use, wherever it was asked for: the card has the keyboard, and
    // would cover it.
    for other in [&apps, &end, &show_settings, &show_setup, &show_install] {
        let conversation = conversation.clone();
        other.connect_activate(move |_, _| conversation.make_room());
    }
    // Approvals answered from the keyboard: Super+Y and Super+N.
    let prompt = Prompt::new(app, sender.clone());
    let sheet = Rc::new(voice::Sheet::new(app));
    let kept = voice::Kept::new(app);
    let under = kept.clone();
    sheet.connect_shown(move |shows| under.gives_way(shows));
    let sign = voice::Sign::new(app, &monitors);
    let pictures = Pictures::new(app, sender.clone());
    // What the agent asks the person.
    let asker = Asker::new(app, sender.clone());
    {
        let conversation = conversation.clone();
        let cards = conversation.clone();
        let told = conversation.clone();
        asker.connect_keyboard(move || told.keyboard_changed());
        let take = gio::SimpleAction::new("answer-question", None);
        let taking = asker.clone();
        take.connect_activate(move |_, _| taking.take());
        app.add_action(&take);
        // One at a time: an answer to a notification, or to the agent.
        {
            let (asks, cards) = (asker.clone(), conversation.clone());
            notes.connect_keyboard(move |takes| {
                if takes {
                    asks.let_go();
                }
                cards.keyboard_changed();
            });
        }
        // The power menu has it too, and comes up in the place of all of them.
        let (map, under) = (overview.clone(), bars.clone());
        let asks = asker.clone();
        let answers = notes.clone();
        power.connect_room(move || {
            answers.popups().let_go();
            map.make_room();
            cards.make_room();
            asks.let_go();
            for bar in under.borrow().iter() {
                bar.close_apps();
            }
        });
        let in_use = {
            let (shown, monitors) = (shown.clone(), display.monitors());
            move || monitor_in_use(&shown.borrow(), &monitors)
        };
        let does = power.clone();
        tasks.connect_power(move |act| does.from_entry(act, in_use().as_ref()));
        // Each of these has the keyboard for itself.
        for other in [
            &apps,
            &end,
            &toggles[0],
            &toggles[1],
            &show_settings,
            &show_setup,
            &show_install,
        ] {
            let (asker, power) = (asker.clone(), power.clone());
            let answers = notes.clone();
            other.connect_activate(move |_, _| {
                answers.popups().let_go();
                asker.let_go();
                power.make_room();
            });
            let onboarding = onboarding.clone();
            other.connect_activate(move |_, _| onboarding.let_go());
        }
    }
    {
        let over = sign.clone();
        conversation.connect_came(move || over.raise());
        let over = sign.clone();
        prompt.connect_came(move || over.raise());
    }
    {
        // What goes, or is put elsewhere, may have hidden an approval until then.
        let goes: Goes = {
            let (prompt, conversation) = (prompt.clone(), conversation.clone());
            Rc::new(move |window, drawn| {
                // Hyprland is asked once for all, and not at all with nothing to look at: the main loop
                // waits for it.
                if !prompt.is_up() && !conversation.asks() {
                    return;
                }
                let screen = Screen::now();
                let look = screen.as_ref().map(cover::Look::approval);
                if look.is_none_or(|look| look.is_under(window, drawn)) {
                    prompt.uncovered();
                }
                conversation.goes(screen.as_ref(), window, drawn);
            })
        };
        sheet.going().connect(goes.clone());
        kept.going().connect(goes.clone());
        sign.going().connect(goes.clone());
        prompt.going().connect(goes.clone());
        notes.popups().going().connect(goes.clone());
        conversation.connect_goes(goes);
        let uncovered = prompt.clone();
        conversation.connect_uncovered(move || uncovered.uncovered());
        let shows_again = {
            let (prompt, chats) = (prompt.clone(), conversation.clone());
            move || {
                prompt.uncovered();
                chats.menu_gone();
            }
        };
        tasks.connect_closed(shows_again.clone());
        password.connect_uncovered(shows_again.clone());
        // What is heard goes out of the way of what is asked for or drawn on, and the sign to its corner.
        let makes_way = {
            let (sheet, kept, sign) = (sheet.clone(), kept.clone(), sign.clone());
            let asker = Rc::downgrade(&asker);
            let pictures = Rc::downgrade(&pictures);
            Rc::new(move || {
                let asks = pictures.upgrade().is_some_and(|pictures| pictures.is_up());
                let questions = asker.upgrade().is_some_and(|asker| asker.is_up());
                // The screen that is frozen for the person's own screenshot, too.
                let veiled = picture::is_veiled();
                let held = asks || questions || veiled || password::is_up();
                sheet.hold(held);
                kept.hold(held);
                sign.hold(held);
            })
        };
        let way = makes_way.clone();
        password.connect_came(move || way());
        let way = makes_way.clone();
        asker.connect_shown(move || way());
        let way = makes_way.clone();
        pictures.connect_came(move || way());
        let way = makes_way.clone();
        let gone = shows_again.clone();
        pictures.connect_gone(move || {
            gone();
            // The next question may come up at once.
            let way = way.clone();
            glib::idle_add_local_once(move || way());
        });
        screenshots.connect_gone(shows_again.clone());
        let (veils, map, uncovered) = (pictures.clone(), overview.clone(), shows_again.clone());
        screenshots.connect_veiled(move |up| {
            veils.set_veiled(up);
            match up {
                // It was in the picture.
                true => map.make_room(),
                false => uncovered(),
            }
        });
        let (veiled, under, way) = (conversation.clone(), bars.clone(), makes_way.clone());
        let asks = asker.clone();
        let menu = power.clone();
        pictures.connect_veiled(move || {
            asks.look_again();
            veiled.keyboard_changed();
            // Also once the picture is taken, when nothing else tells.
            let way = way.clone();
            glib::idle_add_local_once(move || way());
            if picture::is_veiled() {
                menu.make_room();
                for bar in under.borrow().iter() {
                    bar.close_apps();
                }
            }
        });
        let (chats, under) = (conversation.clone(), bars.clone());
        let (waits, uncovered) = (pictures.clone(), prompt.clone());
        let (asks, overview) = (asker.clone(), overview.clone());
        let frozen = screenshots.clone();
        let menu = power.clone();
        let tour = onboarding.clone();
        let popups = notes.clone();
        password.connect_changed(move |up| {
            if up {
                popups.popups().let_go();
            }
            popups.look_again();
            menu.password_changed(up);
            if up {
                tour.let_go();
            }
            frozen.make_room(up);
            asks.look_again();
            chats.keyboard_changed();
            waits.password_changed();
            makes_way();
            if !up {
                // It may have gone long before, with the screen locked.
                uncovered.uncovered();
                chats.menu_gone();
            } else {
                overview.close();
                for bar in under.borrow().iter() {
                    bar.close_apps();
                }
            }
        });
        let clear = {
            let (conversation, bars, docks) = (conversation.clone(), bars.clone(), docks.clone());
            let (sheet, kept, sign) = (sheet.clone(), kept.clone(), sign.clone());
            let (pictures, password) = (pictures.clone(), password.clone());
            let (asker, screenshots) = (asker.clone(), screenshots.clone());
            let (menu, notes) = (power.clone(), notes.clone());
            move |look: Option<&cover::Look>| {
                // All of it goes, not only what comes first.
                let ours = conversation.uncover(look)
                    | sheet.uncover(look)
                    | kept.uncover(look)
                    | pictures.uncover(look)
                    | screenshots.uncover(look)
                    | asker.uncover(look)
                    | menu.uncover(look)
                    | notes.uncover(look);
                let bars: Vec<Over> = bars.borrow().iter().map(|bar| bar.uncover(look)).collect();
                let stays = [password.covers(look), sign.uncover(look)];
                let over = [ours.into(), docks.uncover(look)].into_iter().chain(stays);
                over.chain(bars).max().unwrap_or(Over::Nothing)
            }
        };
        let clear = Rc::new(clear);
        let clears = clear.clone();
        prompt.connect_covered(move || {
            let look = Screen::now().as_ref().map(cover::Look::approval);
            clears(look.as_ref())
        });
        let above = prompt.clone();
        conversation.connect_covered(Rc::new(move |look| {
            let stays = if above.is_over(look) {
                Over::Stays(
                    "The approval at the top of the screen lies over this. Answer it there.",
                )
            } else if look.under_window {
                Over::Stays("Another window may lie over this. Move it away, then approve it.")
            } else {
                Over::Nothing
            };
            clear(Some(look)).max(stays)
        }));
    }
    for (name, approve) in ANSWERS.into_iter().zip([true, false]) {
        // With when the key was pressed, in milliseconds since the machine started.
        let action = gio::SimpleAction::new(name, Some(glib::VariantTy::UINT64));
        let sender = sender.clone();
        action.connect_activate(move |_, pressed| {
            if let Some(pressed) = pressed.and_then(|p| p.get::<u64>()) {
                watch::pressed_with_old_daemon(approve, pressed, sender.clone());
            }
        });
        app.add_action(&action);
    }
    {
        let (pictures, asker) = (pictures.clone(), asker.clone());
        let screenshots = screenshots.clone();
        prompt.connect_changed(move |held, changed| {
            screenshots.make_room(held);
            pictures.make_room(held, changed);
            asker.make_room(held, changed);
        });
    }
    {
        let (password, pictures) = (password.clone(), pictures.clone());
        let (asker, screenshots) = (asker.clone(), screenshots.clone());
        display
            .monitors()
            .connect_items_changed(move |_, _, went, _| {
                let (password, pictures) = (password.clone(), pictures.clone());
                let (asker, screenshots) = (asker.clone(), screenshots.clone());
                // Not while GTK is still at it.
                glib::idle_add_local_once(move || {
                    if went > 0 {
                        password.screen_gone();
                    }
                    screenshots.close();
                    pictures.screens_changed();
                    asker.screens_changed();
                });
            });
    }
    // While the installer waits for Super+Y, held, that is no answer to an approval.
    {
        let installer = onboarding.clone();
        prompt.connect_refused(move |news| installer.refuse_install(news));
        let prompt = prompt.clone();
        onboarding.start(move |status, ours| prompt.show_install(status, ours));
    }
    // While the map of all workspaces is there, nothing else of the shell's comes up.
    {
        let under = bars.clone();
        let (bars, conversation, prompt) = (bars.clone(), conversation.clone(), prompt.clone());
        let sign = sign.clone();
        let menu = power.clone();
        overview.connect_news(move |news| match news {
            News::Opens => {
                menu.make_room();
                for bar in bars.borrow().iter() {
                    bar.close_apps();
                }
                conversation.set_aside(true, true);
                prompt.set_aside(true);
                // The map is over everything: the microphone is never open unseen.
                sign.raise();
            }
            News::Card(request, workspace) => prompt.bring(request, workspace.to_string()),
            News::Closed { stays } => {
                prompt.set_aside(false);
                conversation.set_aside(false, stays);
            }
        });
        let (locked, frozen) = (overview.clone(), screenshots.clone());
        let menu = power.clone();
        let popups = notes.clone();
        password.connect_locked(move || {
            popups.locked();
            menu.make_room();
            frozen.leave();
            locked.close();
            for bar in under.borrow().iter() {
                bar.close_apps();
            }
        });
    }
    watch::start(sender);
    glib::spawn_future_local(async move {
        // `shown` is kept first, and not held after: what is called may read from the compositor, as the card
        // does when it goes, and a monitor that it tells of then gets a bar with what `shown` has.
        while let Ok(update) = updates.recv().await {
            match update {
                Update::Workspaces(workspaces) => {
                    shown.borrow_mut().workspaces = Some(workspaces.clone());
                    for bar in bars.borrow().iter() {
                        bar.show_workspaces(&workspaces);
                    }
                    conversation.show_workspaces(&workspaces);
                    prompt.show_workspace(&workspaces.current);
                    asker.show_workspace(&workspaces.current);
                    overview.show_workspaces(&workspaces);
                    notes.show_workspaces(&workspaces);
                    pointers.look();
                }
                Update::Windows(windows) => {
                    tasks.show_windows(windows);
                    overview.windows_changed();
                    notes.look_again();
                    pointers.look();
                }
                Update::Pointed(place) => pointers.show(place.map(|place| *place)),
                Update::Urgent(address) => tasks.urgent(address),
                Update::Closing(told) => closing.told(told),
                Update::Chosen => login.look(),
                Update::Shortcuts(all) => {
                    shortcuts::show(&all);
                    tasks.read_again();
                }
                Update::Open(id) => tasks.open(&id),
                Update::Elsewhere(what) => {
                    asker.elsewhere(&what);
                    notes.elsewhere(&what);
                    conversation.elsewhere(&what);
                }
                // Hyprland's side of it leaves these alone too, but may be a moment behind.
                Update::Tapped => {
                    let asks = prompt.is_there() || asker.is_there() || pictures.is_there();
                    let takes = password::is_up() || picture::is_veiled() || conversation.is_up();
                    if !asks && !takes {
                        apps.activate(None);
                    }
                }
                Update::Screenshot(ask) => screenshots.begin(ask),
                Update::Power(ask) => {
                    let monitor = monitor_in_use(&shown.borrow(), &monitors);
                    power.asked(ask, monitor.as_ref());
                }
                Update::Configured => {
                    drops.tell_again();
                    onboarding.configured();
                }
                Update::Practised(shortcut) => onboarding.practised(&shortcut),
                Update::Room => {
                    pointers.look();
                    screenshots.room_changed();
                    prompt.room_changed();
                    asker.look_again();
                    notes.look_again();
                }
                Update::Request(request) => {
                    match &request {
                        Request::Gone(_) => pointers.show(None),
                        Request::Finished { id, .. } => pointers.over(*id),
                        _ => {}
                    }
                    conversation.request(&request);
                    // What it does now is told there first.
                    let shown = shown.borrow();
                    overview.show_agent(&shown.agent, shown.workspaces.as_ref(), |id| {
                        conversation.step(id)
                    });
                }
                Update::Usage(usage) => {
                    conversation.show_usage(&usage);
                }
                Update::Voice(mut voice) => {
                    // Not read this once: the request that is being said is the same.
                    if !voice.there {
                        voice.utterance = shown.borrow().voice.utterance;
                    }
                    let was = std::mem::replace(&mut shown.borrow_mut().voice, (*voice).clone());
                    if voice.there && !was.there {
                        conversation.tell_front(true);
                    }
                    for bar in bars.borrow().iter() {
                        bar.voice().show(&voice);
                    }
                    sign.show(&voice);
                    sheet.show(&voice);
                    if voice.utterance != was.utterance {
                        conversation.speaks(voice.utterance);
                    }
                }
                Update::Heard(heard) => match heard {
                    Heard::Said {
                        run,
                        utterance,
                        text,
                    } => match conversation.said(run, utterance, &text) {
                        Ok(()) => sheet.hide(),
                        Err(why) => sheet.problem("not-asked", why, &text),
                    },
                    Heard::Kept { text, why } => kept.keep(&text, &why),
                    Heard::Missed { code, mut words } => {
                        let voice = shown.borrow().voice.clone();
                        if code == "stalled" {
                            words = voice.stalled().into();
                        }
                        let heard = match code.as_str() {
                            "too-long" => voice.transcript.as_str(),
                            "stalled" if voice.hears_a_request() => voice.transcript.as_str(),
                            _ => "",
                        };
                        sheet.problem(&code, &words, heard);
                        if code == "muted" {
                            sign.muted();
                        }
                    }
                    Heard::Progress { job, done } => {
                        for bar in bars.borrow().iter() {
                            bar.voice().progress(job, done);
                        }
                    }
                    Heard::NotDownloaded { why } => {
                        for bar in bars.borrow().iter() {
                            bar.voice().failed(&why);
                        }
                    }
                },
                Update::Alive(answer) => {
                    let _ = answer.try_send(());
                }
                Update::Pressed { approve, at } => {
                    conversation.answered();
                    prompt.press(approve, at);
                }
                Update::NotDecided { id, error } => prompt.not_decided(id, &error),
                Update::Pictures(wanted) => pictures.show(wanted),
                Update::Coders(coders) => tasks.show_coders(coders),
                Update::Questions(asked) => {
                    let waiting = asked.iter().filter_map(|asked| asked.request);
                    waiting.for_each(|id| pointers.waits(id));
                    asker.show(&asked);
                    conversation.show_questions(&asked);
                }
                Update::NotAnswered { id, error } => asker.not_answered(id, &error),
                Update::NotGiven { id, error } => pictures.not_given(id, &error),
                Update::Agent(agent) => {
                    power.show_agent(&agent);
                    let was = std::mem::replace(&mut shown.borrow_mut().agent, (*agent).clone());
                    for bar in bars.borrow().iter() {
                        bar.show_agent(&agent);
                    }
                    let waiting = agent.approvals.iter().filter_map(|asked| asked.request);
                    waiting.for_each(|id| pointers.waits(id));
                    prompt.show(&agent.approvals);
                    if agent.approvals.is_empty() {
                        sheet.comes_back();
                        kept.comes_back();
                        sign.comes_back();
                    } else if agent.approvals != was.approvals {
                        // A tall one on a small screen may have come up over it.
                        sign.raise();
                    }
                    conversation.show_approvals(&agent.approvals);
                    conversation.show_far(&agent.progress);
                    conversation.show_model(&agent);
                    onboarding.show_agent(&agent);
                    let workspaces = shown.borrow().workspaces.clone();
                    overview.show_agent(&agent, workspaces.as_ref(), |id| conversation.step(id));
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn text_sizes_grow_with_the_setting() {
        // In px they wouldn't. The count on a task's icon says why it is.
        let fixed = |line: &&str| line.contains("font-size") && line.contains("px;");
        let fixed: Vec<&str> = super::THEME
            .lines()
            .chain(skyarch_pages::STYLE.lines())
            .filter(fixed)
            .collect();
        assert!(
            fixed.iter().all(|line| line.contains("/* px:")),
            "{fixed:?}"
        );
    }
}
