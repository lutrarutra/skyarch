//! Lists the Wayland globals this client is offered, and whether Hyprland's IPC socket is in
//! reach. Run inside a sandbox to see what the sandbox hides (the M0 Flatpak spike):
//!
//! ```text
//! cargo build --release --target x86_64-unknown-linux-musl -p skyarch-wayland --example globals
//! flatpak run --filesystem=/path/to/it:ro --command=/path/to/it/globals org.gnome.Calculator
//! ```
//!
//! Built static (musl), so it runs on any Flatpak runtime.

use std::path::Path;

use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, QueueHandle};

#[derive(Default)]
struct Globals(Vec<(String, u32)>);

impl Dispatch<wl_registry::WlRegistry, ()> for Globals {
    fn event(
        state: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            interface, version, ..
        } = event
        {
            state.0.push((interface, version));
        }
    }
}

fn main() {
    let connection = Connection::connect_to_env().expect("a Wayland display");
    let mut queue = connection.new_event_queue();
    connection.display().get_registry(&queue.handle(), ());
    let mut globals = Globals::default();
    queue
        .roundtrip(&mut globals)
        .expect("the compositor's globals");
    globals.0.sort();
    println!("{} globals", globals.0.len());
    for (interface, version) in &globals.0 {
        println!("global {interface} v{version}");
    }
    let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE");
    println!(
        "HYPRLAND_INSTANCE_SIGNATURE {}",
        if signature.is_ok() { "set" } else { "unset" }
    );
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
    let hypr = Path::new(&runtime).join("hypr");
    match std::fs::read_dir(&hypr) {
        Ok(entries) => println!("{}: {} entries", hypr.display(), entries.count()),
        Err(e) => println!("{}: {e}", hypr.display()),
    }
}
