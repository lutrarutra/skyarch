//! skyarch-settings: the settings window. `skyarch-settings network` opens a page of it, in the
//! window that is open already if there is one; `skyarch-settings agents codex` an agent's row.

use std::cell::RefCell;
use std::process::ExitCode;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use skyarch_settings::window::{PAGES, Window};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const APP_ID: &str = "ai.skyarch.Settings";

fn main() -> ExitCode {
    skyarch_own::hand_over("skyarch-settings");
    let page = std::env::args().nth(1);
    match page.as_deref() {
        Some("--version" | "-V") => {
            println!("skyarch-settings {VERSION}");
            return ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            println!(
                "skyarch-settings {VERSION}: skyarch's settings\n\n\
                 Usage: skyarch-settings [PAGE | agents AGENT | icons DRAFT | --version | --help]\n\n\
                 Pages: {}",
                names()
            );
            return ExitCode::SUCCESS;
        }
        Some(name) if !PAGES.iter().any(|page| page.name == name) => {
            eprintln!("skyarch-settings: no page {name:?}; there are {}", names());
            return ExitCode::from(2);
        }
        _ => {}
    }

    // The class of any window the application doesn't know of, such as a question over the window:
    // skyarchd goes by it to ask before the agent does something in the settings.
    glib::set_prgname(Some(APP_ID));
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    app.connect_startup(|_| {
        // Without a display, making the window says so.
        if gdk::Display::default().is_some() {
            skyarch_ui::Theme::install(skyarch_settings::STYLE);
            skyarch_settings::logo::use_own_pictures();
            skyarch_settings::logo::follow_scheme();
        }
    });
    let open: Rc<RefCell<Option<Rc<Window>>>> = Rc::default();
    app.connect_command_line(move |app, line| {
        if gdk::Display::default().is_none() {
            eprintln!("skyarch-settings: there is no display");
            return glib::ExitCode::FAILURE;
        }
        let window = open
            .borrow_mut()
            .get_or_insert_with(|| {
                let window = Window::new(app);
                let open = Rc::downgrade(&open);
                // With the window go its pages, and what they follow.
                window.window().connect_destroy(move |_| {
                    if let Some(open) = open.upgrade() {
                        open.take();
                    }
                });
                window
            })
            .clone();
        if let Some(page) = line.arguments().get(1).and_then(|page| page.to_str()) {
            window.show(page);
            let on_it = line
                .arguments()
                .get(2)
                .and_then(|id| id.to_str().map(str::to_owned));
            match (page, on_it) {
                ("agents", Some(agent)) => window.show_agent(&agent),
                ("icons", Some(draft)) => window.show_draft(&draft),
                _ => {}
            }
        }
        window.window().present();
        glib::ExitCode::SUCCESS
    });
    match app.run() {
        glib::ExitCode::SUCCESS => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

fn names() -> String {
    let names: Vec<_> = PAGES.iter().map(|page| page.name).collect();
    names.join(", ")
}
