//! `skyarch-greeter`: skyarch's login screen, as `skyarch-login` starts it for greetd.
//!
//! One surface on each screen shows the sky, as the wallpaper does, and one of them has the time and the field.
//! What the person types goes to PAM through greetd ([`greetd`]), and the desktop starts when this program is gone.
//!
//! Its standard output is for `skyarch-login`: `shown` once the first picture was on a screen, `alive` every two seconds
//! after Hyprland answered, `session` when a session may start, `text` when the person wants the text login.
//! While one of these is missing for too long, that program brings the text login.

mod form;

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use skyarch_greeter::screens::{Screens, Signs, hide_memory};
use skyarch_greeter::{STYLE, people, sessions};

use crate::form::Form;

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

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1).peekable();
    if arguments.peek().is_some_and(|flag| flag == "--version") {
        println!("skyarch-greeter {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    hide_memory("skyarch-greeter");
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
            let form = Form::new(&paths, theme);
            Screens::start(app, &display, &form, Some(Signs::start(&display)));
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
