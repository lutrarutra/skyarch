//! `skyarch-greeter`: skyarch's login screen, as `skyarch-login` starts it for greetd.
//!
//! One surface on each screen shows the sky, as the wallpaper does, and one of them has the time and the field.
//! What the person types goes to PAM through greetd ([`greetd`]), and the desktop starts when this program is gone.
//!
//! Its standard output is for `skyarch-login`: `shown` once the first picture was on a screen, `alive` every two seconds
//! after Hyprland answered, `session` when a session may start, `text` when the person wants the text login.
//! While one of these is missing for too long, that program brings the text login.

mod form;
mod greetd;
mod keyboard;
mod people;
mod power;
mod secret;
mod sessions;

use std::cell::{Cell, RefCell};
use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk::prelude::*;
use gtk::{ApplicationWindow, gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_sky::Place;

use crate::form::Form;

const STYLE: &str = include_str!("style.css");
/// How often it says that it lives.
const BEAT: Duration = Duration::from_secs(2);
/// How often the stars move on, as on the wallpaper.
const REDRAW: Duration = Duration::from_secs(60);

/// Where everything is. The flags are for tests and pictures.
#[derive(Debug)]
pub struct Paths {
    /// Its own folder, for what was chosen under Accessibility.
    pub state: Option<PathBuf>,
    pub looks: PathBuf,
    pub last: PathBuf,
    pub people: Option<PathBuf>,
    pub sessions: PathBuf,
}

impl Paths {
    fn from(mut arguments: impl Iterator<Item = String>) -> Result<Paths, String> {
        let mut paths = Paths {
            state: None,
            looks: people::LOOKS.into(),
            last: people::LAST.into(),
            people: None,
            sessions: sessions::FOLDER.into(),
        };
        while let Some(flag) = arguments.next() {
            let value = arguments.next().ok_or(format!("{flag} needs a value"))?;
            match flag.as_str() {
                "--state" => paths.state = Some(value.into()),
                "--looks" => paths.looks = value.into(),
                "--last" => paths.last = value.into(),
                "--people" => paths.people = Some(value.into()),
                "--sessions" => paths.sessions = value.into(),
                _ => return Err(format!("{flag}: no such flag")),
            }
        }
        Ok(paths)
    }
}

/// A word for `skyarch-login`. Once that is gone, so is what this window is for.
pub fn tell(word: &str) {
    let mut out = std::io::stdout();
    if writeln!(out, "{word}").and_then(|()| out.flush()).is_err() {
        std::process::exit(1);
    }
}

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1).peekable();
    if arguments.peek().is_some_and(|flag| flag == "--version") {
        println!("skyarch-greeter {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    // A crash leaves no picture of the memory, where a password may be, and no other program of this account
    // can look into it.
    let hidden =
        rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable);
    if let Err(e) = hidden {
        eprintln!("skyarch-greeter: its memory could be read: {e}");
    }
    let paths = match Paths::from(arguments) {
        Ok(paths) => Rc::new(paths),
        Err(e) => {
            eprintln!("skyarch-greeter: {e}");
            return ExitCode::from(2);
        }
    };
    let app = gtk::Application::new(
        Some("ai.skyarch.Greeter"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    let theme: Rc<RefCell<Option<skyarch_ui::Theme>>> = Rc::default();
    app.connect_startup({
        let theme = theme.clone();
        move |_| *theme.borrow_mut() = Some(skyarch_ui::Theme::install(STYLE))
    });
    app.connect_activate(move |app| {
        let theme = theme.borrow().clone();
        if let (Some(theme), Some(display)) = (theme, gdk::Display::default()) {
            Screens::start(app, &display, Form::new(&paths, theme));
        }
    });
    // Its own flags aren't GTK's.
    let ended = app.run_with_args::<&str>(&[]);
    if ended == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// A window on each screen, and the form in one of them.
struct Screens {
    app: gtk::Application,
    form: Rc<Form>,
    place: Place,
    windows: RefCell<Vec<Screen>>,
    shown: Cell<bool>,
}

struct Screen {
    window: ApplicationWindow,
    over: gtk::Overlay,
    sky: gtk::DrawingArea,
}

impl Screens {
    fn start(app: &gtk::Application, display: &gdk::Display, form: Rc<Form>) {
        let screens = Rc::new(Screens {
            app: app.clone(),
            form,
            place: skyarch_wallpaper::find_place(""),
            windows: RefCell::default(),
            shown: Cell::new(false),
        });
        // Without a screen for a moment it lives on.
        std::mem::forget(app.hold());
        let monitors = display.monitors();
        screens.place(&monitors);
        monitors.connect_items_changed({
            let screens = screens.clone();
            move |monitors, _, _, _| screens.place(monitors)
        });
        screens.form.connect_look({
            let screens = Rc::downgrade(&screens);
            move || {
                for screen in screens.upgrade().iter().flat_map(|s| s.skies()) {
                    screen.queue_draw();
                }
            }
        });
        glib::timeout_add_local(REDRAW, {
            let screens = screens.clone();
            move || {
                screens
                    .skies()
                    .iter()
                    .for_each(gtk::prelude::WidgetExt::queue_draw);
                glib::ControlFlow::Continue
            }
        });
        glib::timeout_add_local(BEAT, {
            let display = display.clone();
            move || {
                // Waits for Hyprland's answer: where that hangs, no word comes.
                display.sync();
                if screens.shown.get() {
                    tell("alive");
                }
                glib::ControlFlow::Continue
            }
        });
    }

    fn skies(&self) -> Vec<gtk::DrawingArea> {
        self.windows
            .borrow()
            .iter()
            .map(|screen| screen.sky.clone())
            .collect()
    }

    /// Windows for new screens, none for those that are gone, and the form on the first.
    fn place(self: &Rc<Self>, monitors: &gio::ListModel) {
        let there: Vec<gdk::Monitor> = monitors.iter::<gdk::Monitor>().flatten().collect();
        let mut windows = self.windows.borrow_mut();
        windows.retain(|screen| {
            let stays = screen
                .window
                .monitor()
                .is_some_and(|monitor| there.contains(&monitor));
            if !stays {
                self.form.leave(&screen.over);
                screen.window.close();
            }
            stays
        });
        for monitor in &there {
            if !windows
                .iter()
                .any(|screen| screen.window.monitor().as_ref() == Some(monitor))
            {
                windows.push(self.make(monitor));
            }
        }
        // Where it is already it stays: somebody may be typing.
        if !self.form.is_placed()
            && let Some(screen) = windows.first()
        {
            self.form.enter(&screen.over);
            screen.window.set_keyboard_mode(KeyboardMode::Exclusive);
            self.form.focus();
        }
        for screen in windows.iter() {
            screen.window.present();
            // The sun's reflection makes room for the form.
            screen.sky.queue_draw();
        }
    }

    fn make(self: &Rc<Self>, monitor: &gdk::Monitor) -> Screen {
        let window = ApplicationWindow::new(&self.app);
        window.add_css_class("login");
        window.set_title(Some("Log in to skyarch"));
        window.init_layer_shell();
        window.set_layer(Layer::Top);
        window.set_namespace(Some("skyarch-greeter"));
        window.set_monitor(Some(monitor));
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_exclusive_zone(-1);
        self.form.dress(&window);

        // A picture, nothing to read: out of what AT-SPI shows.
        let sky: gtk::DrawingArea = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .build();
        let over = gtk::Overlay::new();
        over.set_child(Some(&sky));
        let (weak, on) = (Rc::downgrade(self), over.downgrade());
        sky.set_draw_func(move |_, cr, width, height| {
            let (Some(screens), Some(over)) = (weak.upgrade(), on.upgrade()) else {
                return;
            };
            let size = (f64::from(width), f64::from(height));
            let palette = if screens.form.is_dark() {
                &skyarch_wallpaper::DARK
            } else {
                &skyarch_wallpaper::LIGHT
            };
            let now = skyarch_sky::julian_day(SystemTime::now());
            let lines = screens.form.lines(&over, height);
            skyarch_wallpaper::draw(cr, size, palette, &screens.place, now, lines);
        });
        window.set_child(Some(&over));
        if !self.shown.get() {
            let screens = Rc::downgrade(self);
            let frames = Cell::new(0);
            // The second frame comes only after Hyprland showed the first.
            window.add_tick_callback(move |window, _| {
                window.queue_draw();
                frames.set(frames.get() + 1);
                if frames.get() < 3 {
                    return glib::ControlFlow::Continue;
                }
                if let Some(screens) = screens.upgrade()
                    && !screens.shown.replace(true)
                {
                    tell("shown");
                    screens.form.settled();
                }
                glib::ControlFlow::Break
            });
        }
        Screen { window, over, sky }
    }
}
