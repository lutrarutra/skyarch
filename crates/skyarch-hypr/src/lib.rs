//! Hyprland IPC client: requests and the event stream.
//!
//! Hyprland exposes two Unix sockets in its instance directory,
//! `$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/`:
//!
//! - `.socket.sock` answers one request per connection (`j/clients` for the windows as JSON, and
//!   so on). Hyprland handles it synchronously, so each request opens a connection, writes, reads
//!   to the end and closes; a connection left open would stall the compositor.
//! - `.socket2.sock` streams events, one `name>>data` line each.
//!
//! This crate speaks both directly; it does not run `hyprctl`. The JSON types keep the fields the
//! agent uses and ignore the rest, so newer Hyprland versions that add fields keep working.
//! Checked against Hyprland 0.57.2 (`tests/fixtures/hyprland-0.57.2/`).

mod animations;
mod arrange;
mod dispatch;
mod error;
mod event;
mod instance;
mod opening;
mod pointer;
mod request;
mod types;

pub use animations::Animations;
pub use arrange::{Area, Axis, Place, Side, Tree};
pub use dispatch::lua_string;
pub use error::Error;
pub use event::{Event, EventStream, UnderPointer};
pub use instance::Instance;
pub use opening::{Opening, next_free, present};
pub use pointer::{
    AGENT_POINTER, Deed, POINTER_DRAGS, POINTER_FADES, POINTER_GLIDES, POINTER_SIZE, POINTER_STAYS,
    POINTER_TAKES_HOLD, Pointed, Spot, along, glide, pointer_box,
};
pub use request::wait_at_most;
pub use types::{
    Address, Bind, Edges, HEARING, KeyboardLayout, LEVEL, Layer, Monitor, PASS_THROUGH, SCREENSHOT,
    SIGN, Under, Version, Window, Workspace, WorkspaceRef, edge_at, passes_through, under,
};

/// Result type of this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;
