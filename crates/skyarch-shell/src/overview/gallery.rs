//! Pictures of the map with made-up workspaces, agents and windows, dark and light: no daemon, bus or Hyprland is
//! needed, and nothing is asked of any. To draw them into a folder:
//!
//! `GALLERY_PNG=folder cargo test -p skyarch-shell --release -- --ignored overview_gallery`
//!
//! Any display will do, as for the shell's other galleries (`usage/gallery.rs`), and as there, take the session
//! bus away (`DBUS_SESSION_BUS_ADDRESS=unix:path=/none`). `GALLERY_TEXT=150` has the text larger.

use std::path::{Path, PathBuf};

use gtk::prelude::*;
use skyarch_hypr::Address;
use skyarch_settings::app_icon::AppIcon;
use skyarch_ui::picture::{draw, lay_out, settle};

use super::map::tests::{agent, approval, monitor, told, window, workspace};
use super::map::{App, Desk, Works, spaces};
use super::taker::Taken;
use super::view::Map;
use crate::runs::nth;

const SCREEN: (i32, i32) = (1920, 1200);

/// So many workspaces, by turns with two windows, one, and none.
fn desk(count: i64) -> Desk {
    let mut windows = Vec::new();
    for id in 1..=count {
        let at = id as u64 * 0x10;
        let focus = 2 * id - 2;
        if id % 3 != 0 {
            windows.push(window(at, "firefox", id, [0, 40, 1200, 1160], focus));
        }
        if id % 3 == 1 {
            let place = [1200, 40, 720, 1160];
            windows.push(window(at + 1, "kitty", id, place, focus + 1));
        }
    }
    Desk {
        monitors: vec![monitor("DP-1", 0, 1, true)],
        workspaces: (1..=count).map(|id| workspace(id, "DP-1")).collect(),
        windows,
    }
}

/// A picture that fades from blue to white.
fn shade(window: Address) -> Taken {
    let (width, height) = (300, 290);
    let grey = |at: u32| [(at % width * 255 / width) as u8, 160, 230];
    Taken {
        window,
        width,
        height,
        rgb: (0..width * height).flat_map(grey).collect(),
    }
}

fn draw_all(folder: &Path) {
    let theme = crate::usage::gallery::start();
    // Nobody looks at the display, so nothing on it moves.
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_enable_animations(false);
    }
    let mut busy = agent([
        (1, told("acting", Some(0x11), Some(1), "1")),
        (2, told("asking", Some(0x20), Some(2), "1")),
        (3, told("done", None, Some(3), "1")),
        (4, told("failed", Some(0x40), Some(4), "1")),
    ]);
    busy.approvals = vec![approval(2)];
    let quiet = agent([]);
    let shown = [
        ("one", 1, &quiet),
        ("four-with-agents", 4, &busy),
        ("eight", 8, &quiet),
        ("fourteen", 14, &busy),
    ];
    for scheme in ["dark", "light"] {
        theme.scheme(scheme);
        for (name, count, agent) in shown {
            let map = Map::new(SCREEN.0, 1.0, None, |_| {});
            let mut works = Works::default();
            works.told(agent, |id| (id == nth(1)).then(|| "Runs cargo test".into()));
            let desk = desk(count);
            let app = |window: &skyarch_hypr::Window| App {
                name: window.class.clone(),
                icon: AppIcon::named(&window.class),
            };
            map.show(spaces(&desk, works.list(), app), works.counts());
            // The others have their icons yet.
            for window in desk.windows.iter().step_by(2) {
                map.picture(shade(window.address));
            }
            let shown = gtk::Window::new();
            shown.add_css_class("overview-window");
            shown.set_default_size(SCREEN.0, SCREEN.1);
            shown.set_child(Some(map.root()));
            shown.present();
            settle();
            lay_out(map.root());
            draw(map.root(), scheme, folder, &format!("overview-{name}"));
            shown.destroy();
        }
    }
}

#[test]
#[ignore = "needs a display"]
fn overview_gallery() {
    let folder = std::env::var_os("GALLERY_PNG").map(PathBuf::from);
    draw_all(&folder.expect("GALLERY_PNG, the folder for the pictures"));
}
