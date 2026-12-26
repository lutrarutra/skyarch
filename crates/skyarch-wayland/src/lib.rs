//! Wayland clients for screen capture and virtual input.
//!
//! Input goes through the compositor's own protocols: a virtual keyboard
//! (`zwp_virtual_keyboard_v1`) with a generated keymap, so any character can be typed without
//! the clipboard and whatever the user's layout, and a virtual pointer
//! (`zwlr_virtual_pointer_v1`) with absolute positions in layout coordinates. Keys sit where the
//! user's layout has them (see [`Layout`]), so the compositor's key bindings see the same key the
//! application does. The daemon talks to the compositor itself; it does not run `wtype` or
//! `ydotool`. Screen capture goes through `ext-image-copy-capture-v1` into shared memory (see
//! [`Capture`]). A key that the user holds to talk comes from Hyprland itself (see [`Shortcut`]). The
//! night light's colour goes through Hyprland's protocol for it (see [`Tint`]). Whether the screen is
//! locked ([`Lock`]) and whether anybody is there ([`Idle`]) come from the compositor too, and
//! [`light`] turns the screens on and off.

mod capture;
mod idle;
mod keymap;
mod keys;
mod layout;
mod lock;
mod session;
mod shortcut;
mod tint;
mod tintable;
mod xkb;

pub use capture::{Capture, Frame, Rect, Settled, Shared, Toplevel};
pub use idle::{Idle, Rest};
pub use keys::{KeyCombo, Keysym, Modifiers, ParseKeyError, keysym_for_char};
pub use layout::{Layout, LayoutNames, Level};
pub use lock::Lock;
pub use session::{Button, Error, LayoutBox, Result, Session, Unused};
pub use shortcut::{Press, Shortcut};
pub use tint::{Tint, warmth};
pub use tintable::tintable;
pub use xkb::keysym_named;
