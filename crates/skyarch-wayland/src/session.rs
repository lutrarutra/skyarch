use std::fmt;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustix::fs::{MemfdFlags, memfd_create};
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_pointer::ButtonState;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::{
    self, ExtIdleNotificationV1,
};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

use crate::keymap::{self, Keymap, Press};
use crate::keys::{KeyCombo, Keysym, Modifiers, keysym_for_char};
use crate::layout::Layout;

/// What can go wrong driving input.
#[derive(Debug)]
pub enum Error {
    /// Connecting to the compositor failed.
    Connect(String),
    /// The compositor doesn't offer a protocol this needs.
    MissingProtocol(&'static str),
    /// The Wayland connection failed.
    Wayland(String),
    /// Shared memory (a keymap or frame file) failed.
    Io(io::Error),
    /// The text contains a character no key can type.
    Untypeable(char),
    /// The keyboard layout has no free key positions for characters it lacks.
    LayoutFull,
    /// The request would press the kill switch, which the agent never does.
    KillSwitch,
    /// A position lies outside the layout.
    OutsideLayout {
        /// The requested position.
        x: i32,
        /// The requested position.
        y: i32,
    },
    /// No output has this name.
    NoOutput {
        /// The requested name.
        name: String,
        /// The outputs there are.
        known: Vec<String>,
    },
    /// No window has this identifier (it closed, or never was).
    NoWindow(String),
    /// The compositor stopped capturing the output (it went away).
    CaptureStopped(String),
    /// Capturing failed otherwise.
    CaptureFailed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Connect(why) => write!(f, "cannot connect to the compositor: {why}"),
            Error::MissingProtocol(name) => write!(f, "the compositor doesn't offer {name}"),
            Error::Wayland(why) => write!(f, "Wayland connection failed: {why}"),
            Error::Io(error) => write!(f, "shared memory: {error}"),
            Error::Untypeable(c) => write!(f, "cannot type the control character {c:?}"),
            Error::LayoutFull => {
                f.write_str("the keyboard layout has no free key positions for extra characters")
            }
            Error::KillSwitch => f.write_str(
                "refused: that is the kill switch combination, which the agent never presses",
            ),
            Error::OutsideLayout { x, y } => write!(f, "{x},{y} is outside every monitor"),
            Error::NoOutput { name, known } => {
                write!(
                    f,
                    "no output named {name:?} (there are: {})",
                    known.join(", ")
                )
            }
            Error::NoWindow(identifier) => write!(f, "no window with identifier {identifier:?}"),
            Error::CaptureStopped(output) => write!(f, "{output}: the compositor stopped capture"),
            Error::CaptureFailed(why) => write!(f, "capture failed: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// Result type of this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// The left button.
    Left,
    /// The right button.
    Right,
    /// The middle button.
    Middle,
}

impl Button {
    /// The Linux input event code (`BTN_LEFT` and so on).
    pub fn code(self) -> u32 {
        match self {
            Button::Left => 0x110,
            Button::Right => 0x111,
            Button::Middle => 0x112,
        }
    }
}

/// The rectangle all monitors span, in the compositor's layout coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutBox {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

/// A connection to the compositor with a virtual keyboard and a virtual pointer.
///
/// The keyboard and pointer are created on first use. Every operation returns once the
/// compositor has processed it (a round trip), so the next observation sees its effect.
pub struct Session {
    pub(crate) connection: Connection,
    pub(crate) queue: EventQueue<State>,
    pub(crate) state: State,
    pub(crate) globals: GlobalList,
    seat: WlSeat,
    layout: Layout,
    keyboard: Option<ZwpVirtualKeyboardV1>,
    pointer: Option<ZwlrVirtualPointerV1>,
    pub(crate) capture: Option<crate::capture::Globals>,
    pub(crate) windows: Option<crate::capture::WindowGlobals>,
    key_delay: Duration,
    started: Instant,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session").finish_non_exhaustive()
    }
}

/// A connection to the compositor: `display` as in [`Session::connect`].
pub(crate) fn connect(display: Option<&str>) -> Result<Connection> {
    match display {
        Some(display) => {
            let path = PathBuf::from(display);
            let path = if path.is_absolute() {
                path
            } else {
                let runtime = std::env::var_os("XDG_RUNTIME_DIR")
                    .ok_or_else(|| Error::Connect("XDG_RUNTIME_DIR is not set".into()))?;
                PathBuf::from(runtime).join(path)
            };
            let stream = UnixStream::connect(&path)
                .map_err(|e| Error::Connect(format!("{}: {e}", path.display())))?;
            Connection::from_socket(stream).map_err(|e| Error::Connect(e.to_string()))
        }
        None => Connection::connect_to_env().map_err(|e| Error::Connect(e.to_string())),
    }
}

impl Session {
    /// Connects to the compositor. `display` names the Wayland socket (`wayland-1`, or a path);
    /// without it, `WAYLAND_DISPLAY` decides. `layout` is the keyboard layout the compositor
    /// matches its key bindings against (see [`Layout`]).
    pub fn connect(display: Option<&str>, layout: Layout) -> Result<Session> {
        let connection = connect(display)?;
        let (globals, queue) =
            registry_queue_init::<State>(&connection).map_err(|e| Error::Wayland(e.to_string()))?;
        let seat = globals
            .bind::<WlSeat, _, _>(&queue.handle(), 1..=7, ())
            .map_err(|_| Error::MissingProtocol("wl_seat"))?;
        Ok(Session {
            connection,
            queue,
            state: State::default(),
            globals,
            seat,
            layout,
            keyboard: None,
            pointer: None,
            capture: None,
            windows: None,
            key_delay: Duration::ZERO,
            started: Instant::now(),
        })
    }

    /// Waits `delay` after each typed character, with the key already sent. Without a delay a text
    /// reaches the compositor in one burst; with one, stopping the process stops the typing.
    pub fn set_key_delay(&mut self, delay: Duration) {
        self.key_delay = delay;
    }

    /// Types and presses keys for `layout` from now on: the compositor's layout changed.
    pub fn set_layout(&mut self, layout: Layout) {
        self.layout = layout;
    }

    /// Types `text` as key presses: newline as Return, tab as Tab. Any character works; long
    /// texts with many distinct characters are typed in parts, each with its own keymap.
    pub fn type_text(&mut self, text: &str) -> Result<()> {
        let keysyms = text
            .chars()
            .map(|c| keysym_for_char(c).ok_or(Error::Untypeable(c)))
            .collect::<Result<Vec<Keysym>>>()?;
        let parts = keymap::split(&self.layout, &keysyms).map_err(|_| Error::LayoutFull)?;
        for part in parts {
            let keymap =
                Keymap::new(&self.layout, part.iter().copied()).map_err(|_| Error::LayoutFull)?;
            self.upload(&keymap)?;
            for keysym in part {
                let press = keymap
                    .press(*keysym)
                    .expect("keymap holds every keysym of its part");
                // Shift where the layout needs it, as a person typing would hold it.
                let modifiers = if press.shift {
                    Modifiers::SHIFT
                } else {
                    Modifiers::NONE
                };
                self.stroke(&keymap, press, modifiers)?;
                if !self.key_delay.is_zero() {
                    self.connection
                        .flush()
                        .map_err(|e| Error::Wayland(e.to_string()))?;
                    std::thread::sleep(self.key_delay);
                }
            }
            self.roundtrip()?;
        }
        Ok(())
    }

    /// Presses a key combination: the modifiers go down, the key is pressed and released, the
    /// modifiers come up.
    pub fn press(&mut self, combo: KeyCombo) -> Result<()> {
        if combo.is_kill_switch() {
            return Err(Error::KillSwitch);
        }
        let keymap = Keymap::new(&self.layout, [combo.keysym]).map_err(|_| Error::LayoutFull)?;
        self.upload(&keymap)?;
        let press = keymap.press(combo.keysym).expect("keymap holds the key");
        // A keysym on the layout's Shift level needs Shift too, as on a physical keyboard.
        let modifiers = if press.shift {
            combo.modifiers | Modifiers::SHIFT
        } else {
            combo.modifiers
        };
        self.stroke(&keymap, press, modifiers)?;
        self.roundtrip()
    }

    /// Lets go of a key that nobody pressed. No application hears of it and no binding goes by it, but the compositor
    /// looks anew at what it does by the last key, such as whether the pointer is drawn.
    pub fn stir(&mut self) -> Result<()> {
        // KEY_UNKNOWN, which no keyboard has.
        const NO_KEY: u32 = 240;
        let keymap = Keymap::new(&self.layout, []).map_err(|_| Error::LayoutFull)?;
        self.upload(&keymap)?;
        let time = self.time();
        self.keyboard()?.key(time, NO_KEY, 0);
        self.roundtrip()
    }

    /// Presses and releases one key with `modifiers` held: modifier keys down, key down and up,
    /// modifier keys up, with the modifier state sent alongside.
    fn stroke(&mut self, keymap: &Keymap, press: Press, modifiers: Modifiers) -> Result<()> {
        let keyboard = self.keyboard()?;
        let modifier_codes = keymap.modifier_codes(modifiers);
        let time = self.time();
        for code in &modifier_codes {
            keyboard.key(time, *code, 1);
        }
        if modifiers != Modifiers::NONE {
            keyboard.modifiers(modifiers.mask(), 0, 0, 0);
        }
        keyboard.key(time, press.code, 1);
        keyboard.key(time, press.code, 0);
        for code in modifier_codes.iter().rev() {
            keyboard.key(time, *code, 0);
        }
        if modifiers != Modifiers::NONE {
            keyboard.modifiers(0, 0, 0, 0);
        }
        Ok(())
    }

    /// Moves the pointer to `x`,`y` in layout coordinates.
    pub fn move_to(&mut self, x: i32, y: i32, layout: LayoutBox) -> Result<()> {
        let inside_x = x.checked_sub(layout.x).and_then(|d| u32::try_from(d).ok());
        let inside_y = y.checked_sub(layout.y).and_then(|d| u32::try_from(d).ok());
        let (Some(dx), Some(dy)) = (inside_x, inside_y) else {
            return Err(Error::OutsideLayout { x, y });
        };
        if dx >= layout.width || dy >= layout.height {
            return Err(Error::OutsideLayout { x, y });
        }
        let pointer = self.pointer()?;
        pointer.motion_absolute(self.time(), dx, dy, layout.width, layout.height);
        pointer.frame();
        self.roundtrip()
    }

    /// Drags with `button` from `from` to `to` (layout coordinates): pressed at the start, moved
    /// there in small steps over about a fifth of a second, as a hand would, so that what follows
    /// the pointer sees it move, then released.
    pub fn drag(
        &mut self,
        from: (i32, i32),
        to: (i32, i32),
        button: Button,
        layout: LayoutBox,
    ) -> Result<()> {
        const STEPS: i32 = 24;
        const STEP: std::time::Duration = std::time::Duration::from_millis(8);
        self.move_to(from.0, from.1, layout)?;
        let pointer = self.pointer()?;
        pointer.button(self.time(), button.code(), ButtonState::Pressed);
        pointer.frame();
        self.roundtrip()?;
        for step in 1..=STEPS {
            std::thread::sleep(STEP);
            let x = from.0 + (to.0 - from.0) * step / STEPS;
            let y = from.1 + (to.1 - from.1) * step / STEPS;
            self.move_to(x, y, layout)?;
        }
        let pointer = self.pointer()?;
        pointer.button(self.time(), button.code(), ButtonState::Released);
        pointer.frame();
        self.roundtrip()
    }

    /// Clicks `button` where the pointer is.
    pub fn click(&mut self, button: Button) -> Result<()> {
        let pointer = self.pointer()?;
        let time = self.time();
        pointer.button(time, button.code(), ButtonState::Pressed);
        pointer.frame();
        pointer.button(time, button.code(), ButtonState::Released);
        pointer.frame();
        self.roundtrip()
    }

    /// Has the compositor watch for `quiet` without a use of the seat's keyboard, pointer or touch screen,
    /// which counts from now, for [`Session::wait_unused`]. What keeps the screen awake doesn't count.
    ///
    /// The virtual pointer counts as a use too.
    pub fn watch_unused(&mut self, quiet: Duration) -> Result<Unused> {
        let handle = self.queue.handle();
        let notifier = self
            .globals
            .bind::<ExtIdleNotifierV1, _, _>(&handle, 2..=2, ())
            .map_err(|_| Error::MissingProtocol("ext_idle_notifier_v1"))?;
        let quiet = u32::try_from(quiet.as_millis()).unwrap_or(u32::MAX);
        let unused = Arc::new(AtomicBool::new(false));
        let notification =
            notifier.get_input_idle_notification(quiet, &self.seat, &handle, Arc::clone(&unused));
        Ok(Unused {
            unused,
            notification,
            notifier,
        })
    }

    /// Waits until the seat is unused as `watch` asked, at most `limit`; whether it is. A pause that falls
    /// between two waits of one watch counts too, as long as it lasts.
    pub fn wait_unused(&mut self, watch: &Unused, limit: Duration) -> Result<bool> {
        // It may have ended since the last one.
        self.roundtrip()?;
        self.dispatch_until(Some(Instant::now() + limit), |_| watch.is_unused())
    }

    fn keyboard(&mut self) -> Result<ZwpVirtualKeyboardV1> {
        if let Some(keyboard) = &self.keyboard {
            return Ok(keyboard.clone());
        }
        let handle = self.queue.handle();
        let manager = self
            .globals
            .bind::<ZwpVirtualKeyboardManagerV1, _, _>(&handle, 1..=1, ())
            .map_err(|_| Error::MissingProtocol("zwp_virtual_keyboard_manager_v1"))?;
        let keyboard = manager.create_virtual_keyboard(&self.seat, &handle, ());
        self.keyboard = Some(keyboard.clone());
        Ok(keyboard)
    }

    fn pointer(&mut self) -> Result<ZwlrVirtualPointerV1> {
        if let Some(pointer) = &self.pointer {
            return Ok(pointer.clone());
        }
        let handle = self.queue.handle();
        let manager = self
            .globals
            .bind::<ZwlrVirtualPointerManagerV1, _, _>(&handle, 1..=2, ())
            .map_err(|_| Error::MissingProtocol("zwlr_virtual_pointer_manager_v1"))?;
        let pointer = manager.create_virtual_pointer(Some(&self.seat), &handle, ());
        self.pointer = Some(pointer.clone());
        Ok(pointer)
    }

    /// Sends `keymap` to the compositor through a memory file, as the protocol requires.
    fn upload(&mut self, keymap: &Keymap) -> Result<()> {
        let keyboard = self.keyboard()?;
        let fd =
            memfd_create("skyarch-keymap", MemfdFlags::CLOEXEC).map_err(|e| Error::Io(e.into()))?;
        let mut file = File::from(fd);
        file.write_all(keymap.text().as_bytes())
            .and_then(|()| file.write_all(&[0]))
            .map_err(Error::Io)?;
        let size = u32::try_from(keymap.text().len() + 1).expect("keymaps are small");
        // 1 is WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1.
        keyboard.keymap(1, file.as_fd(), size);
        // The descriptor is sent on flush; keep the file open until then.
        self.connection
            .flush()
            .map_err(|e| Error::Wayland(e.to_string()))
    }

    pub(crate) fn roundtrip(&mut self) -> Result<()> {
        self.queue
            .roundtrip(&mut self.state)
            .map(|_| ())
            .map_err(|e| Error::Wayland(e.to_string()))
    }

    /// Milliseconds since the session started, for event timestamps.
    fn time(&self) -> u32 {
        // Wraps after 49 days, as Wayland timestamps do.
        self.started.elapsed().as_millis() as u32
    }
}

/// Wayland dispatch state: what the compositor has told us. The seat's events are ignored and the
/// virtual devices have none; outputs and capture are in `capture.rs`.
#[derive(Debug, Default)]
pub(crate) struct State {
    pub(crate) outputs: Vec<crate::capture::Output>,
    pub(crate) toplevels: Vec<crate::capture::ToplevelHandle>,
    pub(crate) capture: crate::capture::CaptureState,
}

/// The compositor watches for a pause in the use of the seat, as long as this is there.
#[derive(Debug)]
pub struct Unused {
    /// It has been unused for as long as that.
    unused: Arc<AtomicBool>,
    notification: ExtIdleNotificationV1,
    notifier: ExtIdleNotifierV1,
}

impl Unused {
    /// Whether the seat is unused, as far as the compositor's events were read ([`Session::wait_unused`]).
    pub fn is_unused(&self) -> bool {
        self.unused.load(Ordering::Relaxed)
    }
}

impl Drop for Unused {
    fn drop(&mut self) {
        self.notification.destroy();
        self.notifier.destroy();
    }
}

impl Dispatch<ExtIdleNotificationV1, Arc<AtomicBool>> for State {
    fn event(
        _: &mut State,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        unused: &Arc<AtomicBool>,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => unused.store(true, Ordering::Relaxed),
            ext_idle_notification_v1::Event::Resumed => unused.store(false, Ordering::Relaxed),
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut State,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

delegate_noop!(State: ExtIdleNotifierV1);
delegate_noop!(State: ignore WlSeat);
delegate_noop!(State: ZwpVirtualKeyboardManagerV1);
delegate_noop!(State: ZwpVirtualKeyboardV1);
delegate_noop!(State: ZwlrVirtualPointerManagerV1);
delegate_noop!(State: ZwlrVirtualPointerV1);
