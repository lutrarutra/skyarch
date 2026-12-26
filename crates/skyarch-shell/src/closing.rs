//! A window that is closed waits out of sight for a while before it is asked to close, and comes back with a key, or by
//! itself when it has a question: `config/hypr/skyarch.lua` does all that ("Closing a window"), and tells of it with
//! events. Here is what it can't know or do: whether a command runs in the window, or it hears the microphone; the note
//! that says what became of it; that its music stops meanwhile; and starting an application whose window has closed.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, Label, Orientation, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_hypr::{Address, Event, Instance, Window, lua_string};
use skyarch_system::sound::Server;
use skyarch_ui as ui;
use zbus::blocking::Connection;
use zbus::blocking::fdo::{DBusProxy, PropertiesProxy};

use crate::power::losses;
use crate::shortcuts;
use crate::tasks::Tasks;

/// How long a note stays.
const STAYS: Duration = Duration::from_secs(5);
/// Over what is at the bottom, in layout pixels: as the level has it.
const BELOW: i32 = 48;

/// What skyarch.lua tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// What runs in the window? It is about to be closed.
    Look { window: Address, pid: i64 },
    /// It is closed only when that is asked for again, with the keys or, without `keys`, in a menu.
    Sure {
        window: Address,
        class: String,
        open: Option<Open>,
        keys: bool,
    },
    /// It is away, and waits.
    Gone { window: Address, class: String },
    /// The person has it back.
    Back(Address),
    /// It came back by itself, as it didn't close.
    Asks(Address),
    /// It has closed.
    Closed(Address),
    /// Its application is to be started again: the window has closed before.
    Reopen(String),
    /// There is none to bring back.
    None,
}

/// What would be broken off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Open {
    /// This program runs in the terminal.
    Runs(String),
    /// The application hears the microphone, as in a call.
    Hears,
}

impl Told {
    pub fn of(event: &Event) -> Option<Told> {
        let Event::Other { name, data } = event else {
            return None;
        };
        let words = data
            .strip_prefix("skyarch-close ")
            .filter(|_| name == "custom")?;
        let words: Vec<&str> = words.split('\t').collect();
        let window = |at: usize| words.get(at)?.parse::<Address>().ok();
        let class = |at: usize| words.get(at).map(|class| (*class).to_owned());
        Some(match *words.first()? {
            "look" => Told::Look {
                window: window(1)?,
                pid: words.get(2)?.parse().ok()?,
            },
            "sure" => Told::Sure {
                window: window(1)?,
                class: class(2)?,
                open: match words.get(4).copied() {
                    Some("runs") => Some(Open::Runs(words[5..].join(" "))),
                    Some("hears") => Some(Open::Hears),
                    _ => None,
                },
                keys: words.get(3) == Some(&"keys"),
            },
            "gone" => Told::Gone {
                window: window(1)?,
                class: class(2)?,
            },
            "back" => Told::Back(window(1)?),
            "asks" => Told::Asks(window(1)?),
            "closed" => Told::Closed(window(1)?),
            "reopen" => Told::Reopen(class(1)?),
            "none" => Told::None,
            _ => return None,
        })
    }
}

/// A line, with the keys of a shortcut in it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Words {
    before: String,
    /// The shortcut's name; its keys and `after` aren't said where it is off.
    keys: Option<&'static str>,
    after: String,
}

impl Words {
    fn just(words: impl Into<String>) -> Words {
        Words {
            before: words.into(),
            keys: None,
            after: String::new(),
        }
    }

    fn with(before: impl Into<String>, keys: &'static str, after: impl Into<String>) -> Words {
        Words {
            keys: Some(keys),
            after: after.into(),
            ..Words::just(before)
        }
    }

    fn gone(name: &str, waiting: usize) -> Words {
        match waiting {
            0 | 1 => Words::with(format!("{name} closed"), "reopen", "brings it back"),
            n => Words::with(
                format!("{name} closed, {n} windows by now"),
                "reopen",
                "brings the last back",
            ),
        }
    }

    fn sure(name: &str, open: Option<&Open>, keys: bool) -> Words {
        let why = match open {
            Some(Open::Runs(program)) => format!("{program} still runs in {name}"),
            Some(Open::Hears) => format!("{name} uses the microphone"),
            None => format!("Close {name}?"),
        };
        match keys {
            true => Words::with(why, "close", "again closes it"),
            false => Words::just(format!("{why} · Close again closes it")),
        }
    }
}

pub struct Closing {
    tasks: Rc<Tasks>,
    window: ApplicationWindow,
    line: gtk::Box,
    /// Which note shows.
    turn: Cell<u32>,
    /// Those that wait now, in the order they were closed.
    waiting: std::cell::RefCell<Vec<Address>>,
    music: mpsc::Sender<Music>,
}

impl Closing {
    pub fn new(app: &Application, tasks: &Rc<Tasks>) -> Rc<Closing> {
        let window = ApplicationWindow::new(app);
        window.add_css_class("level");
        window.set_title(Some("skyarch note"));
        window.init_layer_shell();
        window.set_namespace(Some(skyarch_hypr::LEVEL));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_anchor(Edge::Bottom, true);
        window.set_margin(Edge::Bottom, BELOW);
        window.set_default_size(1, 1);
        window.set_can_target(false);
        window.connect_map(crate::conversation::pass_through);
        let line = gtk::Box::new(Orientation::Horizontal, 5);
        line.add_css_class("level-card");
        line.add_css_class("closed-note");
        window.set_child(Some(&line));
        Rc::new(Closing {
            tasks: tasks.clone(),
            window,
            line,
            turn: Cell::default(),
            waiting: Default::default(),
            music: Music::player(),
        })
    }

    pub fn told(self: &Rc<Self>, told: Told) {
        match told {
            Told::Look { window, pid } => self.look(window, pid),
            Told::Sure {
                window,
                class,
                open,
                keys,
            } => {
                let name = self.name(&class, Some(window));
                self.say(&Words::sure(&name, open.as_ref(), keys));
            }
            Told::Gone { window, class } => {
                self.waiting.borrow_mut().push(window);
                if let Some(pid) = self.alone(window) {
                    let _ = self.music.send(Music::Pause(window, pid));
                }
                let waiting = self.waiting.borrow().len();
                self.say(&Words::gone(&self.name(&class, Some(window)), waiting));
            }
            Told::Back(window) => {
                self.leaves(window);
                let _ = self.music.send(Music::GoOn(window));
                self.window.set_visible(false);
            }
            Told::Asks(window) => {
                self.leaves(window);
                let _ = self.music.send(Music::GoOn(window));
                self.tasks.urgent(window);
                let name = self.name("", Some(window));
                self.say(&Words::just(format!("{name} didn't close, so it is back")));
            }
            Told::Closed(window) => {
                self.leaves(window);
                let _ = self.music.send(Music::Forget(window));
            }
            Told::Reopen(class) => {
                let app = self.tasks.apps().for_window(&class).cloned();
                let started = app.is_some_and(|app| self.tasks.launch(&app, false));
                if !started {
                    let name = self.name(&class, None);
                    self.say(&Words::just(format!("{name} can't be opened again")));
                }
            }
            Told::None => self.say(&Words::just("No closed window to bring back")),
        }
    }

    fn leaves(&self, window: Address) {
        self.waiting.borrow_mut().retain(|one| *one != window);
    }

    /// The process of `window`, where that has no other window.
    fn alone(&self, window: Address) -> Option<i64> {
        let windows = Instance::find().ok()?.windows().ok()?;
        let pid = windows.iter().find(|w| w.address == window)?.pid;
        (windows.iter().filter(|w| w.pid == pid).count() == 1).then_some(pid)
    }

    /// What people call the application whose windows have this class, no longer than fits.
    fn name(&self, class: &str, window: Option<Address>) -> String {
        const MOST: usize = 36;

        let name = self.full_name(class, window);
        match name.char_indices().nth(MOST) {
            Some((at, _)) => name[..at].trim_end().to_owned() + "…",
            None => name,
        }
    }

    fn full_name(&self, class: &str, window: Option<Address>) -> String {
        let windows = self.tasks.windows();
        let window = window.and_then(|address| windows.iter().find(|w| w.address == address));
        let class = window.map_or(class, |w| &w.class);
        if class == crate::APP_ID {
            return "skyarch".into();
        }
        if let Some(app) = self.tasks.apps().for_window(class) {
            return app.name.clone();
        }
        match class {
            "" => "The window".into(),
            class => class.to_owned(),
        }
    }

    /// Answers what skyarch.lua waits for, though not for long.
    fn look(self: &Rc<Self>, window: Address, pid: i64) {
        let name = self.full_name("", Some(window));
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(move || match losses::runs_in(pid) {
                Some(program) => Some(Open::Runs(program)),
                None => {
                    let sound = Server::session().read().ok()?;
                    hears(&sound.listening, &name).then_some(Open::Hears)
                }
            });
            let (why, program) = match found.await.ok().flatten() {
                Some(Open::Runs(program)) => ("runs", program),
                Some(Open::Hears) => ("hears", String::new()),
                None => ("", String::new()),
            };
            let answer = format!(
                "skyarch_close_known({}, {}, {})",
                lua_string(&window.to_string()),
                lua_string(why),
                lua_string(&program)
            );
            if let Ok(hyprland) = Instance::find()
                && let Err(e) = hyprland.eval(&answer)
            {
                eprintln!("skyarch-shell: closing a window: {e}");
            }
        });
    }

    fn say(self: &Rc<Self>, words: &Words) {
        ui::clear(&self.line);
        let caps = words.keys.map(shortcuts::caps).unwrap_or_default();
        self.line.append(&Label::new(Some(&words.before)));
        if !caps.is_empty() {
            self.line.append(&Label::new(Some("·")));
            for cap in &caps {
                self.line.append(&ui::key(cap));
            }
            self.line.append(&Label::new(Some(&words.after)));
        }
        // It is as wide as what it says now.
        self.window.set_default_size(1, 1);
        self.window.present();
        let turn = self.turn.get().wrapping_add(1);
        self.turn.set(turn);
        let this = Rc::downgrade(self);
        glib::timeout_add_local_once(STAYS, move || {
            if let Some(this) = this.upgrade()
                && this.turn.get() == turn
            {
                this.window.set_visible(false);
            }
        });
    }
}

/// Whether the application `name` is one of those that hear the microphone. Browsers call that "Brave input".
fn hears(listening: &[String], name: &str) -> bool {
    let name = name.to_lowercase();
    let mut listening = listening.iter().map(|one| one.to_lowercase());
    listening.any(|one| {
        one.strip_prefix(&name)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
    })
}

/// What becomes of the music of a window that is away: its player pauses, as players offer over D-Bus, and goes on when
/// the window is back. Its streams aren't muted: the sound server would remember that for the application.
enum Music {
    Pause(Address, i64),
    GoOn(Address),
    Forget(Address),
}

impl Music {
    /// Does one after the other, beside the shell: a player may take its time.
    fn player() -> mpsc::Sender<Music> {
        let (sender, all) = mpsc::channel();
        std::thread::spawn(move || {
            let mut paused: HashMap<Address, Vec<String>> = HashMap::new();
            for one in all {
                let done = match one {
                    Music::Pause(window, pid) => pause(pid).map(|players| {
                        paused.insert(window, players);
                    }),
                    Music::GoOn(window) => (paused.remove(&window).into_iter().flatten())
                        .try_for_each(|player| go_on(&player)),
                    Music::Forget(window) => {
                        paused.remove(&window);
                        Ok(())
                    }
                };
                if let Err(e) = done {
                    eprintln!("skyarch-shell: the music of a closed window: {e}");
                }
            }
        });
        sender
    }
}

const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PLAYERS: &str = "/org/mpris/MediaPlayer2";

/// Pauses what the process plays; the players that did, by their names on the bus.
fn pause(pid: i64) -> zbus::Result<Vec<String>> {
    let bus = Connection::session()?;
    let names = DBusProxy::new(&bus)?;
    let mut paused = Vec::new();
    for name in names.list_names()? {
        if !name.starts_with("org.mpris.MediaPlayer2.") {
            continue;
        }
        let Ok(owner) = names.get_connection_unix_process_id(name.inner().clone()) else {
            continue;
        };
        if losses::is_part_of(i64::from(owner), pid) && status(&bus, &name)? == "Playing" {
            bus.call_method(Some(name.as_str()), PLAYERS, Some(PLAYER), "Pause", &())?;
            paused.push(name.to_string());
        }
    }
    Ok(paused)
}

fn go_on(player: &str) -> zbus::Result<()> {
    let bus = Connection::session()?;
    // The person may have stopped it meanwhile.
    if status(&bus, player)? == "Paused" {
        bus.call_method(Some(player), PLAYERS, Some(PLAYER), "Play", &())?;
    }
    Ok(())
}

fn status(bus: &Connection, player: &str) -> zbus::Result<String> {
    let of = PropertiesProxy::builder(bus)
        .destination(player.to_owned())?
        .path(PLAYERS)?
        .build()?;
    let status = of.get(PLAYER.try_into()?, "PlaybackStatus")?;
    Ok(String::try_from(status)?)
}

/// Closes each window as the keys do; without skyarch's configuration, as its close button would.
pub fn close(windows: &[Window]) {
    let Ok(hyprland) = Instance::find() else {
        return;
    };
    for window in windows {
        let address = lua_string(&window.address.to_string());
        if hyprland.eval(&format!("skyarch_close({address})")).is_err() {
            crate::tasks::close(std::slice::from_ref(window));
        }
    }
}

/// Brings back all that wait, to be asked like the others as the session ends; the windows there are then.
pub fn bring_back() -> Option<Vec<Window>> {
    let hyprland = Instance::find().ok()?;
    if let Err(e) = hyprland.eval("skyarch_close_none()") {
        eprintln!("skyarch-shell: windows that were closed: {e}");
    }
    let mut windows = hyprland.windows().ok()?;
    windows.retain(|w| !w.workspace.is_closing());
    Some(windows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(data: &str) -> Option<Told> {
        Told::of(&Event::Other {
            name: "custom".into(),
            data: data.into(),
        })
    }

    #[test]
    fn what_hyprland_tells_is_understood() {
        let window: Address = "0x5a".parse().unwrap();
        assert_eq!(
            told("skyarch-close look\t0x5a\t12"),
            Some(Told::Look { window, pid: 12 })
        );
        let sure = |open, keys| Told::Sure {
            window,
            class: "kitty".into(),
            open,
            keys,
        };
        assert_eq!(
            told("skyarch-close sure\t0x5a\tkitty\tkeys\truns\ta\tb"),
            Some(sure(Some(Open::Runs("a b".into())), true))
        );
        assert_eq!(
            told("skyarch-close sure\t0x5a\tkitty\t\thears\t"),
            Some(sure(Some(Open::Hears), false))
        );
        assert_eq!(
            told("skyarch-close sure\t0x5a\tkitty\tkeys\t\t"),
            Some(sure(None, true))
        );
        assert_eq!(
            told("skyarch-close reopen\tkitty"),
            Some(Told::Reopen("kitty".into()))
        );
        assert_eq!(told("skyarch-close back\t0x5a"), Some(Told::Back(window)));
        assert_eq!(told("skyarch-close none"), Some(Told::None));
        assert_eq!(told("skyarch-close look\tnowhere\t1"), None);
        assert_eq!(told("skyarch-power menu"), None);
    }

    #[test]
    fn a_note_says_what_brings_it_back_or_closes_it() {
        assert_eq!(
            Words::gone("Text Editor", 1),
            Words::with("Text Editor closed", "reopen", "brings it back")
        );
        assert_eq!(
            Words::gone("Files", 3).before,
            "Files closed, 3 windows by now"
        );
        let runs = Open::Runs("make".into());
        assert_eq!(
            Words::sure("kitty", Some(&runs), true),
            Words::with("make still runs in kitty", "close", "again closes it")
        );
        assert_eq!(
            Words::sure("kitty", Some(&runs), false).before,
            "make still runs in kitty · Close again closes it"
        );
    }

    #[test]
    fn who_hears_the_microphone_is_known_by_its_name() {
        let listening = ["Brave input".to_owned(), "Firefox".to_owned()];
        assert!(hears(&listening, "Brave") && hears(&listening, "Firefox"));
        assert!(!hears(&listening, "Fire") && !hears(&listening, "Files"));
    }
}
