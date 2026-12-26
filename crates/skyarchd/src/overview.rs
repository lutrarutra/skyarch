//! Small pictures of the windows for the shell's map of all workspaces (its `overview.rs`), each of one window
//! alone: Hyprland renders it for the capture, also on a workspace that isn't shown.
//!
//! The daemon takes them as it is the only program of skyarch's that may capture. They are for the person who looks
//! at the map, and only the shell gets them (`bus/overview.rs`): no model sees one, none is written anywhere, and
//! none is kept here. Nothing of skyarch's own windows is taken, as in every other picture, and nothing on a locked
//! screen.
//!
//! The connection they are taken over is made for the first, and goes when the map closes, or when none was asked
//! for in a while ([`UNUSED`]): the shell may have ended with the map open.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use skyarch_hypr::{Address, Instance};
use skyarch_wayland::{Capture, Layout, Session};

use crate::away::Locked;
use crate::desktop::{Error, identifier_for};
use crate::own;

/// How long a window's first picture may take. It comes at once, but from a program that hangs.
const FIRST_WITHIN: Duration = Duration::from_secs(1);
/// How long the next one is waited for: it only comes if something changed.
const NEXT_WITHIN: Duration = Duration::from_millis(150);
/// How long without being asked the connection is kept.
const UNUSED: Duration = Duration::from_secs(10);
/// The widest and highest picture, in pixels: a window that fills a workspace, on a large screen.
const LARGEST: u32 = 1600;

/// A window's picture, as packed RGB rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Small {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// What takes them: a handle, which clones share.
#[derive(Debug, Clone)]
pub struct Lens(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    hyprland: Instance,
    locked: Locked,
    open: Mutex<Option<Open>>,
}

/// While the map is open.
struct Open {
    session: Session,
    windows: HashMap<Address, Capture>,
    used: Instant,
}

impl std::fmt::Debug for Open {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Open")
            .field("windows", &self.windows.len())
            .finish_non_exhaustive()
    }
}

impl Lens {
    pub fn new(hyprland: Instance, locked: Locked) -> Lens {
        Lens(Arc::new(Shared {
            hyprland,
            locked,
            open: Mutex::default(),
        }))
    }

    /// What `window` shows, at most this wide and high. `None` when it is as it was the last time, or has
    /// nothing to see: all of one colour, as Hyprland paints a window that is to be in no picture.
    pub fn picture(
        &self,
        window: Address,
        width: u32,
        height: u32,
    ) -> Result<Option<Small>, Error> {
        self.0.in_sight()?;
        let windows = self.0.hyprland.windows()?;
        let window = windows
            .iter()
            .find(|w| w.address == window)
            .ok_or("that window has closed")?;
        if own::is_shells(window) {
            return Err("skyarch's own windows are in no picture".into());
        }
        let mut open = self.0.open();
        if open.is_none() {
            let display = self
                .0
                .hyprland
                .wayland_display()
                .ok_or("Hyprland's lock file names no Wayland display")?;
            // It only looks: no key is pressed over this connection.
            let session = Session::connect(Some(display), Layout::from_keys([]))?;
            *open = Some(Open {
                session,
                windows: HashMap::new(),
                used: Instant::now(),
            });
            close_unused(Arc::downgrade(&self.0))?;
        }
        let taking = open.as_mut().expect("opened above");
        taking.used = Instant::now();
        // Those that closed take nothing with them otherwise.
        taking
            .windows
            .retain(|address, _| windows.iter().any(|w| w.address == *address));
        let mut within = NEXT_WITHIN;
        if !taking.windows.contains_key(&window.address) {
            within = FIRST_WITHIN;
            let toplevels = taking.session.toplevels()?;
            let identifier = identifier_for(window, &toplevels)
                .ok_or("the compositor doesn't let that window be captured")?;
            let capture = taking.session.capture_window(&identifier, false)?;
            taking.windows.insert(window.address, capture);
        }
        let capture = taking.windows.get_mut(&window.address).expect("just made");
        let frame = match taking
            .session
            .next_frame(capture, Some(Instant::now() + within))
        {
            Ok(frame) => frame,
            Err(e) => {
                taking.windows.remove(&window.address);
                return Err(e.into());
            }
        };
        // Let go before the work on it: others may be waiting.
        drop(open);
        let small = frame.map(|frame| {
            let (width, height, rgb) =
                frame.rgb_scaled(width.clamp(1, LARGEST), height.clamp(1, LARGEST));
            Small { width, height, rgb }
        });
        // It may have been locked meanwhile.
        self.0.in_sight()?;
        Ok(small.filter(|small| !is_plain(&small.rgb)))
    }

    /// The map has closed.
    pub fn close(&self) {
        *self.0.open() = None;
    }
}

impl Shared {
    fn open(&self) -> MutexGuard<'_, Option<Open>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn in_sight(&self) -> Result<(), Error> {
        self.locked.refuses_now(&self.hyprland, false)
    }
}

/// Closes the connection once nothing was asked for in a while, from a thread that ends with it.
fn close_unused(shared: Weak<Shared>) -> std::io::Result<()> {
    let watch = move || {
        loop {
            thread::sleep(UNUSED / 2);
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let mut open = shared.open();
            match open.as_ref() {
                Some(taking) if taking.used.elapsed() < UNUSED => {}
                _ => {
                    *open = None;
                    return;
                }
            }
        }
    };
    thread::Builder::new()
        .name("overview".into())
        .spawn(watch)
        .map(drop)
}

/// Whether all of a picture is the same colour.
fn is_plain(rgb: &[u8]) -> bool {
    let (pixels, _) = rgb.as_chunks::<3>();
    pixels.windows(2).all(|two| two[0] == two[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_of_one_colour_shows_nothing() {
        assert!(is_plain(&[0; 12]));
        assert!(is_plain(&[]));
        assert!(!is_plain(&[0, 0, 0, 0, 0, 0, 0, 0, 1]));
        // Grey is one colour, not the same number in each place of it.
        assert!(is_plain(&[1, 2, 3, 1, 2, 3]));
    }
}
