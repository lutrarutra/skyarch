//! The apps and windows the bar and the dock show, and what a click on them does: the installed
//! apps, the pinned ones, Hyprland's windows, and the windows that asked for attention (until they
//! get focus). Whoever shows them is told of each change (`connect_changed`).

use std::cell::{Ref, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Align, Orientation, gdk, gio, glib};
use skyarch_apps::coding::Models;
use skyarch_apps::{App, Apps};
use skyarch_hypr::{Address, Instance, Opening, Window, lua_string, present};
use skyarch_settings::app_icon::AppIcon;

use crate::closing;
use crate::coders::{self, Coder, Logo};
use crate::password;
use crate::power::{self, Act};
use crate::screenshot;
use crate::shelf::{self, Entry};
use crate::watch;

#[derive(Default)]
pub struct Tasks {
    apps: RefCell<Apps>,
    pins: RefCell<Vec<String>>,
    windows: RefCell<Vec<Window>>,
    /// Those closed a moment ago, which can come back (closing.rs).
    closing: RefCell<Vec<Window>>,
    /// The developer agents that run in terminals.
    coders: RefCell<Vec<Coder>>,
    /// Window classes that matched no app when the apps were last read.
    unknown: RefCell<HashSet<String>>,
    /// Windows that asked for attention and haven't had focus since.
    urgent: RefCell<HashSet<Address>>,
    watchers: RefCell<Vec<Rc<dyn Fn()>>>,
    /// Who is told that a menu closed.
    closed: RefCell<Option<Rc<dyn Fn()>>>,
    /// Takes a screenshot: an entry of the Apps menu that is no program.
    screenshot: RefCell<Option<Rc<dyn Fn()>>>,
    /// Locks, restarts and so on: the other entries that are none.
    power: RefCell<Option<Does>>,
}

/// What an entry of the power menu's does.
type Does = Rc<dyn Fn(Act)>;

/// The installed apps, and the shell's own entries.
fn installed() -> Apps {
    let mut apps = Apps::load();
    apps.add(screenshot::entry());
    for entry in power::entries() {
        apps.add(entry);
    }
    apps
}

impl Tasks {
    pub fn new() -> Rc<Tasks> {
        let apps = installed();
        let pins = shelf::load_pins(&apps);
        Rc::new(Tasks {
            apps: RefCell::new(apps),
            pins: RefCell::new(pins),
            ..Tasks::default()
        })
    }

    /// Calls `changed` after every change.
    pub fn connect_changed(&self, changed: impl Fn() + 'static) {
        self.watchers.borrow_mut().push(Rc::new(changed));
    }

    /// Calls `closed` whenever a menu of the bar or the dock closes, or the Apps menu: what was under it
    /// can be seen again.
    pub fn connect_closed(&self, closed: impl Fn() + 'static) {
        *self.closed.borrow_mut() = Some(Rc::new(closed));
    }

    /// Calls `does` when an entry of the power menu's is opened.
    pub fn connect_power(&self, does: impl Fn(Act) + 'static) {
        *self.power.borrow_mut() = Some(Rc::new(does));
    }

    /// Reads the installed apps again: the shell's own entries changed, or the keys that they say.
    pub fn read_again(&self) {
        *self.apps.borrow_mut() = installed();
        self.changed();
    }

    /// Calls `taken` when the entry for a screenshot is opened.
    pub fn connect_screenshot(&self, taken: impl Fn() + 'static) {
        *self.screenshot.borrow_mut() = Some(Rc::new(taken));
    }

    /// Starts the application with this ID, for a shortcut of the user's own; one that isn't installed any more
    /// is nothing to start.
    pub fn open(&self, id: &str) {
        let app = self.apps.borrow().by_id(id).cloned();
        match app {
            Some(app) => {
                self.launch(&app, false);
            }
            None => eprintln!("skyarch-shell: a shortcut opens {id}, which isn't installed"),
        }
    }

    /// Tells of `menu` when it closes.
    pub fn follow_menu(self: &Rc<Self>, menu: &impl IsA<gtk::Widget>) {
        let tasks = Rc::downgrade(self);
        menu.connect_unmap(move |_| {
            let closed = tasks.upgrade().and_then(|t| t.closed.borrow().clone());
            if let Some(closed) = closed {
                closed();
            }
        });
    }

    fn changed(&self) {
        let watchers: Vec<_> = self.watchers.borrow().clone();
        for watcher in watchers {
            watcher();
        }
    }

    pub fn apps(&self) -> Ref<'_, Apps> {
        self.apps.borrow()
    }

    pub fn pins(&self) -> Ref<'_, Vec<String>> {
        self.pins.borrow()
    }

    /// Hyprland's windows, as last told.
    pub fn windows(&self) -> Ref<'_, Vec<Window>> {
        self.windows.borrow()
    }

    /// Hyprland's windows, as it lists them now.
    pub fn show_windows(&self, windows: Vec<Window>) {
        // For the person these are closed (closing.rs).
        let (closing, windows) = (windows.into_iter()).partition(|w| w.workspace.is_closing());
        *self.closing.borrow_mut() = closing;
        let windows: Vec<Window> = windows;
        // A window no app claims may be from an app installed since the apps were read.
        let unknown: HashSet<String> = {
            let apps = self.apps.borrow();
            windows
                .iter()
                .filter(|w| !w.class.is_empty() && apps.for_window(&w.class).is_none())
                .map(|w| w.class.clone())
                .collect()
        };
        if !unknown.is_subset(&self.unknown.borrow()) {
            let apps = installed();
            let still = unknown
                .into_iter()
                .filter(|class| apps.for_window(class).is_none())
                .collect();
            *self.apps.borrow_mut() = apps;
            *self.unknown.borrow_mut() = still;
        }
        // A window stops asking once it has focus, or once it's gone.
        self.urgent.borrow_mut().retain(|address| {
            windows
                .iter()
                .any(|w| w.address == *address && !w.has_focus())
        });
        *self.windows.borrow_mut() = windows;
        self.changed();
    }

    /// A window asks for attention; the one with focus already has it.
    pub fn urgent(&self, address: Address) {
        let asks = self
            .windows
            .borrow()
            .iter()
            .any(|w| w.address == address && !w.has_focus());
        if asks && self.urgent.borrow_mut().insert(address) {
            self.changed();
        }
    }

    /// Whether one of the entry's windows asks for attention.
    pub fn wants_attention(&self, entry: &Entry) -> bool {
        let urgent = self.urgent.borrow();
        entry.windows.iter().any(|w| urgent.contains(&w.address))
    }

    /// The dock's entries: the pins, then the other apps with windows.
    pub fn entries(&self) -> Vec<Entry> {
        shelf::entries(
            &self.pins.borrow(),
            &self.apps.borrow(),
            &self.windows.borrow(),
        )
    }

    /// The bar's entries: the apps with windows on each workspace, by its ID. Not a window for which the logos of the
    /// agents in it stand.
    pub fn spaces(&self) -> BTreeMap<i64, Vec<Entry>> {
        let coders = self.coders.borrow();
        let mut windows = self.windows.borrow().clone();
        windows.retain(|w| !coders::stands_in(&coders, w));
        shelf::spaces(&self.pins.borrow(), &self.apps.borrow(), &windows)
    }

    /// The developer agents that run now.
    pub fn show_coders(&self, coders: Vec<Coder>) {
        if *self.coders.borrow() != coders {
            *self.coders.borrow_mut() = coders;
            self.changed();
        }
    }

    /// Their logos on each workspace.
    pub fn logos(&self) -> BTreeMap<i64, Vec<Logo>> {
        let mut windows = self.windows.borrow().clone();
        windows.extend(self.closing.borrow().iter().cloned());
        coders::logos(&self.coders.borrow(), &windows)
    }

    /// Whether the window of an agent asks for attention.
    pub fn is_urgent(&self, logo: &Logo) -> bool {
        let urgent = self.urgent.borrow();
        logo.window
            .as_ref()
            .is_some_and(|w| urgent.contains(&w.address))
    }

    /// The terminal that an agent runs in, with its window only.
    pub fn terminal_of(&self, logo: &Logo) -> Option<Entry> {
        shelf::of_window(&self.apps.borrow(), logo.window.as_ref()?)
    }

    /// A click on an agent's logo: its window comes to the front, with its tab, also one that was hidden or closed a
    /// moment ago. Where the window isn't known, the person goes to its `workspace`.
    pub fn show_coder(&self, logo: &Logo, workspace: i64) {
        match &logo.window {
            Some(window) => {
                focus(window);
                watch::show_coder(logo.coder.pid);
            }
            None => go_to(&workspace.to_string()),
        }
    }

    /// A click on an app of a workspace in the bar: focuses its next window there (see
    /// [`Entry::next_window`]), or starts it when it has none.
    pub fn activate(&self, entry: &Entry) {
        match entry.next_window() {
            Some(window) => focus(window),
            None => {
                if let Some(app) = &entry.app {
                    self.launch(app, false);
                }
            }
        }
    }

    /// Starts `app` (another window of it, if it has some) on the workspace the person is on, or `apart` on
    /// the next free one, where they go. An app that has one window and no more is brought there.
    /// False when it couldn't be started.
    pub fn launch(&self, app: &App, apart: bool) -> bool {
        if app.id == screenshot::ENTRY {
            let taken = self.screenshot.borrow().clone();
            return taken.map(|taken| taken()).is_some();
        }
        if let Some(act) = Act::of_entry(&app.id) {
            let does = self.power.borrow().clone();
            return does.map(|does| does(act)).is_some();
        }
        if app.terminal {
            return self.in_terminal(&app.exec, &app.id, apart);
        }
        start(&app.id, &app.own_classes(), apart, |windows| Begin {
            command: match windows {
                [] => app.exec.clone(),
                _ => app.another_window(),
            },
            bring: app.new_window.is_none(),
            alone: app.one_window,
        })
    }

    /// Opens the file or folder at `path` in `app`, in the same places.
    pub fn open_in(&self, app: &App, path: &str, apart: bool) -> bool {
        let place = place(apart);
        start(&app.id, &app.own_classes(), apart, |windows| {
            // A browser that has a window elsewhere would show it there.
            let away = |w: &Window| place.is_none() || w.workspace.rule() != place;
            let another = windows
                .iter()
                .any(away)
                .then(|| skyarch_links::in_new_window(app, path))
                .flatten();
            Begin {
                command: another.map_or_else(|| app.command_for(path), |command| quoted(&command)),
                bring: app.new_window.is_none(),
                alone: false,
            }
        })
    }

    /// Opens `path` in the default app for its type (the file manager for a folder), in the same places.
    pub fn open_file(&self, path: &Path, folder: bool, apart: bool) {
        let mime = if folder {
            "inode/directory".to_owned()
        } else {
            let kind = gio::content_type_guess(Some(path), None).0;
            gio::content_type_get_mime_type(&kind)
                .map_or_else(|| "application/octet-stream".to_owned(), |m| m.to_string())
        };
        let apps = self.apps();
        let Some(app) = apps.default_for(&mime) else {
            eprintln!("skyarch-shell: no app opens {mime} ({})", path.display());
            return;
        };
        self.open_in(app, &path.to_string_lossy(), apart);
    }

    /// Starts the developer agent `name` in a new window of the terminal, with what `handed` has for it
    /// ([`skyarch_apps::coding::Handed`]), in the same places. The task itself is on no command line of a shell's.
    pub fn begin_agent(&self, handed: &Path, name: &str, apart: bool) -> bool {
        let words = [
            beside("skyarch"),
            "agent".into(),
            "begin".into(),
            handed.to_string_lossy().into_owned(),
        ];
        self.in_terminal(&quoted(&words), name, apart)
    }

    /// Runs `command` in a new window of the terminal.
    fn in_terminal(&self, command: &str, what: &str, apart: bool) -> bool {
        let apps = self.apps.borrow();
        apps.terminal().is_some_and(|terminal| {
            start(what, &terminal.own_classes(), apart, |_| Begin {
                command: format!("{} -e {command}", terminal.exec),
                bring: false,
                alone: false,
            })
        })
    }

    /// Pins the app with this desktop file ID, at the end, or unpins it.
    pub fn set_pinned(&self, id: &str, pinned: bool) {
        {
            let mut pins = self.pins.borrow_mut();
            pins.retain(|pin| pin != id);
            if pinned {
                pins.push(id.to_owned());
            }
            if let Err(e) = shelf::save_pins(&pins) {
                eprintln!("skyarch-shell: saving the pinned apps: {e}");
            }
        }
        self.changed();
    }

    pub fn is_pinned(&self, id: &str) -> bool {
        self.pins.borrow().iter().any(|pin| pin == id)
    }
}

/// How an app is started.
pub struct Begin {
    pub command: String,
    /// If no window opens, the one it has comes here. Not for an app that is known to open several: that is
    /// only slow, and its window elsewhere stays there.
    pub bring: bool,
    /// It has one window only.
    pub alone: bool,
}

/// Has `told` hear which models the person's developer agent `id` can be started with, their `own` or skyarch's copy, once
/// that said so: `skyarch agent models`, which sees to it that it takes no longer than some seconds.
pub fn agent_models(id: &str, own: bool, told: impl FnOnce(Result<Models, String>) + 'static) {
    let mut command = Command::new(beside("skyarch"));
    command.args(["agent", "models", id]);
    if own {
        command.arg("--own");
    }
    let (tell, hear) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let said = command.stdin(Stdio::null()).output();
        let models = said.map_err(|e| e.to_string()).and_then(|said| {
            let error = || String::from_utf8_lossy(&said.stderr).trim().to_owned();
            serde_json::from_slice(&said.stdout).map_err(|_| error())
        });
        let _ = tell.send_blocking(models);
    });
    glib::spawn_future_local(async move {
        if let Ok(models) = hear.recv().await {
            told(models);
        }
    });
}

/// The program `name` beside this shell, as another skyarch may be in /usr; else whichever there is.
fn beside(name: &str) -> String {
    let beside = std::env::current_exe().map(|own| own.with_file_name(name));
    let beside = beside.ok().filter(|program| program.exists());
    beside.map_or(name.into(), |program| {
        program.to_string_lossy().into_owned()
    })
}

/// Opens the settings on `page`, which may name what to show there too (`agents codex`), or brings them.
pub fn open_settings(page: &str) {
    if password::is_up() {
        return;
    }
    // Any program can ask the shell for this: words, and never a command.
    let words = page.split_whitespace().map(str::to_owned);
    // The daemon takes keys and costs from no others.
    let settings = beside("skyarch-settings");
    let argv: Vec<String> = std::iter::once(settings).chain(words).collect();
    let classes = ["ai.skyarch.settings".to_owned()];
    start("the settings", &classes, false, |_| Begin {
        command: quoted(&argv),
        bring: true,
        alone: true,
    });
}

/// Brings the person to `workspace`.
pub fn go_to(workspace: &str) {
    dispatch(&format!(
        "hl.dsp.focus({{ workspace = {} }})",
        lua_string(workspace)
    ));
}

/// The workspace that something started now is for, as window rules name it.
pub fn place(apart: bool) -> Option<String> {
    if apart {
        return crate::apart::next().map(|number| number.to_string());
    }
    present(&Instance::find().ok()?.monitors().ok()?)
}

/// Starts an app whose windows have one of `classes`, for the click or key just handled, on the workspace the
/// person is on or `apart`; `begin` is told the windows it has, and `what` names it if it fails.
pub fn start(
    what: &str,
    classes: &[String],
    apart: bool,
    begin: impl FnOnce(&[Window]) -> Begin,
) -> bool {
    let Ok(hyprland) = Instance::find() else {
        return false;
    };
    // Before anything else asks for the display: it goes with the last key or click.
    let token = activation_token();
    let mut windows = hyprland.windows().unwrap_or_default();
    windows.retain(|w| w.mapped && classes.contains(&w.class.to_lowercase()));
    let Begin {
        command,
        bring,
        alone,
    } = begin(&windows);
    if let Some(workspace) = place(apart) {
        if apart {
            go_to(&workspace);
        }
        let opening = Opening {
            workspace,
            classes: classes.to_vec(),
            bring,
            alone,
            behind: false,
        };
        // Without skyarch's module the window opens wherever Hyprland has it.
        if let Err(e) = hyprland.opens(&opening) {
            eprintln!("skyarch-shell: {what} may open on another workspace: {e}");
        }
    }
    match hyprland.exec(&with_token(&command, token.as_deref())) {
        Ok(_) => true,
        Err(e) => {
            eprintln!("skyarch-shell: starting {what}: {e}");
            false
        }
    }
}

/// A token that says that what is started now is the person's doing: GTK asks Hyprland for one with the
/// serial of their last click or key. An app that runs already opens the new window itself, and hands
/// the token on with it: the window then gets the focus also while the agent works in the app.
pub fn activation_token() -> Option<glib::GString> {
    let context = gdk::Display::default()?.app_launch_context();
    context.startup_notify_id(gio::AppInfo::NONE, &[])
}

/// `command` with `token` in its environment, by both the names that apps look for.
fn with_token(command: &str, token: Option<&str>) -> String {
    let Some(token) = token else {
        return command.to_owned();
    };
    let token = quoted(&[token.to_owned()]);
    format!("XDG_ACTIVATION_TOKEN={token} DESKTOP_STARTUP_ID={token} {command}")
}

/// `argv` as one command line for the shell Hyprland runs commands with.
pub fn quoted(argv: &[String]) -> String {
    let words: Vec<String> = argv
        .iter()
        .map(|word| format!("'{}'", word.replace('\'', r"'\''")))
        .collect();
    words.join(" ")
}

/// Brings `window` forward, on whatever workspace it is. A hidden one goes back to the workspace it was
/// hidden from (`skyarch.lua` sees to that, whoever focuses it).
pub fn focus(window: &Window) {
    dispatch(&format!(
        "hl.dsp.focus({{ window = {} }})",
        lua_string(&format!("address:{}", window.address))
    ));
}

/// Hides each window, as Super + M does the one with the focus.
fn hide(windows: &[Window]) {
    let Ok(hyprland) = Instance::find() else {
        return;
    };
    for window in windows {
        let address = lua_string(&format!("address:{}", window.address));
        if let Err(e) = hyprland.eval(&format!("skyarch_hide({address})")) {
            eprintln!("skyarch-shell: hiding a window: {e}");
        }
    }
}

/// Asks each window to close at once, as its close button would. What the person closes goes by [`closing::close`].
pub fn close(windows: &[Window]) {
    for window in windows {
        dispatch(&format!(
            "hl.dsp.window.close({{ window = {} }})",
            lua_string(&format!("address:{}", window.address))
        ));
    }
}

pub fn dispatch(expression: &str) {
    if let Ok(hyprland) = Instance::find()
        && let Err(e) = hyprland.dispatch(expression)
    {
        eprintln!("skyarch-shell: {expression}: {e}");
    }
}

/// One item of an app's menu.
pub struct MenuItem {
    label: String,
    image: gtk::Image,
    destructive: bool,
    action: Box<dyn Fn()>,
}

impl MenuItem {
    /// An item with one of the shell's icons.
    pub fn new(label: impl Into<String>, icon: &str, action: impl Fn() + 'static) -> Self {
        MenuItem {
            label: label.into(),
            image: skyarch_ui::icon(icon),
            destructive: false,
            action: Box::new(action),
        }
    }

    /// An item with an app's own icon.
    pub fn app(label: impl Into<String>, icon: &AppIcon, action: impl Fn() + 'static) -> Self {
        let image: gtk::Image = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .build();
        icon.show(&image);
        image.set_pixel_size(16);
        image.add_css_class("app-icon");
        MenuItem {
            label: label.into(),
            image,
            destructive: false,
            action: Box::new(action),
        }
    }

    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }
}

/// The items for an app's right button menu, as things are now: open it or another window, pin
/// or unpin it, hide its windows and show the hidden ones, close them (those given).
pub fn app_menu(tasks: &Rc<Tasks>, entry: &Entry, pin_words: (&str, &str)) -> Vec<MenuItem> {
    let mut items = Vec::new();
    if let Some(app) = &entry.app {
        let weak = Rc::downgrade(tasks);
        let owned = app.clone();
        let label = if entry.windows.is_empty() {
            "Open"
        } else {
            "New window"
        };
        items.push(MenuItem::new(label, "lucide-plus-symbolic", move || {
            if let Some(tasks) = weak.upgrade() {
                tasks.launch(&owned, false);
            }
        }));
        let pinned = tasks.is_pinned(&app.id);
        let weak = Rc::downgrade(tasks);
        let id = app.id.clone();
        let (label, icon) = if pinned {
            (pin_words.1, "lucide-pin-off-symbolic")
        } else {
            (pin_words.0, "lucide-pin-symbolic")
        };
        items.push(MenuItem::new(label, icon, move || {
            if let Some(tasks) = weak.upgrade() {
                tasks.set_pinned(&id, !pinned);
            }
        }));
    }
    let counted = |what: &str, n: usize| match n {
        1 => what.to_owned(),
        n => format!("{what} {n} windows"),
    };
    // Those on a special workspace are away already, and none of them would be in the bar.
    let visible = entry.visible().iter().filter(|w| w.workspace.id > 0);
    let visible: Vec<Window> = visible.cloned().collect();
    if !visible.is_empty() {
        let label = counted("Hide", visible.len());
        items.push(MenuItem::new(label, "lucide-eye-off-symbolic", move || {
            hide(&visible)
        }));
    }
    let hidden = entry.put_away().to_vec();
    if !hidden.is_empty() {
        let label = counted("Show", hidden.len());
        // The one used last comes last, and keeps the focus.
        items.push(MenuItem::new(label, "lucide-eye-symbolic", move || {
            hidden.iter().rev().for_each(focus)
        }));
    }
    if !entry.windows.is_empty() {
        let windows = entry.windows.clone();
        let label = counted("Close", windows.len());
        items.push(
            MenuItem::new(label, "lucide-x-symbolic", move || closing::close(&windows))
                .destructive(),
        );
    }
    items
}

/// Fills `menu` with a heading and `items`, each closing the menu when chosen.
pub fn fill_menu(menu: &gtk::Popover, heading: &str, items: Vec<MenuItem>) {
    let list = gtk::Box::new(Orientation::Vertical, 0);
    let title = gtk::Label::new(Some(heading));
    title.add_css_class("heading");
    title.set_halign(Align::Start);
    list.append(&title);
    for item in items {
        let button = gtk::Button::new();
        button.add_css_class("menu-item");
        if item.destructive {
            button.add_css_class("destructive");
        }
        let content = gtk::Box::new(Orientation::Horizontal, 8);
        content.append(&item.image);
        let text = gtk::Label::new(Some(&item.label));
        text.set_halign(Align::Start);
        content.append(&text);
        button.set_child(Some(&content));
        button.update_property(&[gtk::accessible::Property::Label(&item.label)]);
        let popover = menu.clone();
        let action = item.action;
        button.connect_clicked(move |_| {
            popover.popdown();
            action();
        });
        list.append(&button);
    }
    menu.set_child(Some(&list));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_keeps_its_words_through_the_shell() {
        let argv = ["/home/a b/claude", "auth", "it's"].map(str::to_owned);
        assert_eq!(quoted(&argv), r"'/home/a b/claude' 'auth' 'it'\''s'");
    }

    #[test]
    fn a_started_app_gets_the_token_of_the_click() {
        assert_eq!(
            with_token("firefox --new-window", Some("a-1")),
            "XDG_ACTIVATION_TOKEN='a-1' DESKTOP_STARTUP_ID='a-1' firefox --new-window"
        );
        assert_eq!(with_token("firefox", None), "firefox");
    }
}
