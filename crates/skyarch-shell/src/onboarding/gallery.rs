//! Both windows of the onboarding on each of their pages, filled in with made-up things: no daemon,
//! installer or bus is needed, and nothing is asked of any. To draw them, dark and light, large and
//! small, into a folder:
//!
//! `GALLERY_PNG=folder cargo test -p skyarch-shell --release -- --ignored onboarding_gallery`
//!
//! Any display will do, as for the shell's other gallery (`usage/gallery.rs`), and as there, take the
//! session bus away (`DBUS_SESSION_BUS_ADDRESS=unix:path=/none`).

use std::path::{Path, PathBuf};

use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, gio};
use skyarch_setup::first::SetupPage;
use skyarch_setup::flow::Page;
use skyarch_setup::install::{Disk, InstallPage, Partition};
use skyarch_setup::install1::{Confirm, State, Status};
use skyarch_ui::Theme;
use skyarch_ui::picture::{draw, lay_out, settle};

use super::install::Install;
use super::setup::Setup;
use super::{Desk, Onboarding};
use crate::usage::gallery::{agents, start};
use crate::watch::{Agent, AgentOption};

/// Large as they open, and as small as on half a small screen.
const SIZES: [(&str, (i32, i32)); 2] = [("", (720, 700)), ("-small", (380, 520))];

fn disks() -> Vec<Disk> {
    let disk = |name: &str, model: &str, size: u64| Disk {
        name: name.into(),
        id: name.into(),
        model: model.into(),
        size,
        usable: true,
        ..Disk::default()
    };
    let part = |label: &str, fs: &str, size: u64| Partition {
        name: "nvme0n1p1".into(),
        size,
        fs: fs.into(),
        label: label.into(),
    };
    vec![
        Disk {
            partitions: vec![
                part("SYSTEM", "vfat", 272_629_760),
                part("Windows", "ntfs", 1_999_286_304_768),
            ],
            ..disk("nvme0n1", "Made-up SSD 990", 2_000_398_934_016)
        },
        Disk {
            fs: "crypto_LUKS".into(),
            ..disk("sda", "Made-up backup disk", 1_000_204_886_016)
        },
        Disk {
            removable: true,
            usable: false,
            why: "skyarch is running from it".into(),
            ..disk("sdb", "Made-up USB stick", 30_752_636_928)
        },
    ]
}

/// The pages the person fills in, and what the service does.
fn installs() -> Vec<(String, InstallPage, Status)> {
    let mut installs: Vec<(String, InstallPage, Status)> = InstallPage::ALL
        .iter()
        .filter(|page| !matches!(page, InstallPage::Progress | InstallPage::Done))
        .map(|page| (page.id().to_owned(), *page, Status::default()))
        .collect();
    let service = |name: &str, state, stage: &str, message: &str, holding| {
        let status = Status {
            state,
            stage: stage.into(),
            message: message.into(),
            confirm: (state == State::Confirm).then(|| Confirm {
                disk: "nvme0n1".into(),
                model: "Made-up SSD 990".into(),
                size: 2_000_398_934_016,
                user: "ada".into(),
                host: "skyarch".into(),
                encrypted: true,
                by: "the window".into(),
                keys: "Super+Y".into(),
                hold: 2,
                seconds: 30,
                warning: String::new(),
            }),
            holding,
            ..Status::default()
        };
        (name.to_owned(), InstallPage::Review, status)
    };
    let (name, page, mut others) =
        service("keys-of-another", State::Confirm, "checking", "", false);
    if let Some(confirm) = others.confirm.as_mut() {
        confirm.by = "another program".into();
    }
    installs.extend([
        (name, page, others),
        service("keys", State::Confirm, "checking", "", false),
        service("keys-held", State::Confirm, "checking", "", true),
        service("installing", State::Installing, "base", "", false),
        service(
            "failed",
            State::Failed,
            "desktop",
            "The packages couldn't be downloaded: the network went away",
            false,
        ),
        service("done", State::Done, "finishing", "", false),
    ]);
    installs
}

/// The pages of the setup, and the one on agents as they were before anything was done.
fn setups() -> Vec<(String, SetupPage, Agent)> {
    let with = |claude: &dyn Fn(&mut AgentOption)| {
        let mut agent = agents();
        for option in agent.agents.iter_mut().filter(|a| a.is_harness()) {
            claude(option);
        }
        for (id, name) in [
            ("codex", "Codex"),
            ("pi", "Pi"),
            ("opencode", "OpenCode"),
            ("antigravity", "Antigravity"),
        ] {
            agent.agents.push(AgentOption {
                id: id.into(),
                name: name.into(),
                ..AgentOption::default()
            });
        }
        agent
    };
    let mut setups: Vec<_> = SetupPage::ALL
        .iter()
        .map(|page| (page.id().to_owned(), *page, with(&|_| {})))
        .collect();
    let missing = with(&|claude| {
        *claude = AgentOption {
            id: claude.id.clone(),
            name: claude.name.clone(),
            ..AgentOption::default()
        };
    });
    let signed_out = with(&|claude| {
        claude.signed_in = Some(false);
        claude.models.clear();
    });
    setups.push(("agents-missing".into(), SetupPage::Agents, missing));
    setups.push(("agents-signed-out".into(), SetupPage::Agents, signed_out));
    setups
}

fn picture(window: &ApplicationWindow, scheme: &str, folder: &Path, name: &str) {
    settle();
    let content = window.child().expect("the window's content");
    lay_out(&content);
    draw(&content, scheme, folder, name);
    window.destroy();
}

fn draw_all(theme: &Theme, folder: &Path) {
    let app = Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).expect("an app");
    // Nobody looks at the display, so nothing on it moves: a page would never have come in. The bars
    // stay over the content, as on a screen, and may have faded.
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_enable_animations(false);
    }
    for scheme in ["dark", "light"] {
        theme.scheme(scheme);
        for (shape, (width, height)) in SIZES {
            for (name, page, status) in installs() {
                let install = Install::pictured(&app, page, &status, &disks());
                install.window().set_default_size(width, height);
                install.present();
                let name = format!("install-{name}{shape}");
                picture(install.window(), scheme, folder, &name);
            }
            for (name, page, agent) in setups() {
                let setup = Setup::pictured(&app, page, &agent);
                setup.window().set_default_size(width, height);
                let name = format!("setup-{name}{shape}");
                picture(setup.window(), scheme, folder, &name);
            }
        }
    }
}

#[test]
#[ignore = "needs a display"]
fn onboarding_gallery() {
    let folder = std::env::var_os("GALLERY_PNG").map(PathBuf::from);
    let folder = folder.expect("GALLERY_PNG, the folder for the pictures");
    draw_all(&start(), &folder);
}

/// No tour is begun here.
fn desk() -> Desk {
    Desk {
        open: Box::new(|| None),
        clear: Box::new(|| {}),
        monitor: Box::new(|| None),
        bar_below: Box::new(|| false),
    }
}

/// Closed, a window is let go of, and opened again it is another one: GTK can't show the old one
/// again.
///
/// `cargo test -p skyarch-shell --release -- --ignored opened_again`
#[test]
#[ignore = "needs a display"]
fn a_window_closed_is_a_new_one_when_opened_again() {
    let _theme = start();
    let app = Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).expect("an app");
    let onboarding = Onboarding::new(&app, |_, _| {}, desk);
    let opens: [(&str, &dyn Fn()); 2] = [
        ("Install skyarch", &|| onboarding.open_install()),
        ("Set up skyarch", &|| {
            onboarding.open_setup(&[SetupPage::Safety])
        }),
    ];
    let mut kept = Vec::new();
    for (title, open) in opens {
        for turn in 0..3 {
            open();
            settle();
            let windows = app.windows();
            assert_eq!(windows.len(), 1, "{title}, {turn}");
            let window = windows[0].downgrade();
            assert_eq!(windows[0].title().as_deref(), Some(title));
            assert!(windows[0].is_visible(), "{title}, {turn}");
            // As X and Super + C do.
            windows[0].close();
            drop(windows);
            settle();
            assert!(app.windows().is_empty(), "{title}, {turn}");
            if window.upgrade().is_some() {
                kept.push((title, turn));
            }
        }
    }
    assert!(
        kept.is_empty(),
        "closed, but something holds them: {kept:?}"
    );
}
