//! Screen capture through `ext-image-copy-capture-v1`.
//!
//! A [`Capture`] is a capture session on one output, or on one window
//! (`ext-foreign-toplevel-image-capture-source`, which the compositor renders for the capture
//! even when the window's workspace isn't shown). Each [`Session::next_frame`] asks the
//! compositor for the next frame; Hyprland copies it when the output next renders, so on a still
//! screen the first frame comes at once and later ones only when something changes. Hyprland
//! marks every frame as fully damaged, so [`Frame::changed_since`] compares the pixels instead.
//!
//! Frames are copied into shared memory and read back with `pread`, which keeps this module free
//! of `unsafe` (no `mmap`).

use std::collections::BTreeMap;
use std::fs::File;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{MemfdFlags, memfd_create};
use wayland_client::backend::WaylandError;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_client::event_created_child;
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::{
    self, ExtForeignToplevelHandleV1,
};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_list_v1::{
    self, ExtForeignToplevelListV1,
};
use wayland_protocols::ext::image_capture_source::v1::client::ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1;
use wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1;
use wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1;
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_frame_v1::{
    self, ExtImageCopyCaptureFrameV1, FailureReason,
};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::{
    ExtImageCopyCaptureManagerV1, Options,
};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_session_v1::{
    self, ExtImageCopyCaptureSessionV1,
};

use crate::session::{Error, Result, Session, State};

/// What waiting for a still screen gave.
#[derive(Debug)]
pub struct Settled {
    /// The last frame.
    pub frame: Frame,
    /// Whether the screen was still for the quiet time; false when the timeout came first.
    pub still: bool,
    /// Each change waited for: when it came (after the wait began) and where.
    pub changes: Vec<(Duration, Rect)>,
}

/// A rectangle in buffer pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    /// Left edge.
    pub x: u32,
    /// Top edge.
    pub y: u32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl Rect {
    /// Whether the rectangle is no bigger than a text cursor: at most 4 pixels thick and 64
    /// long, either way up. A progress bar is as thin but longer, and typed text is wider.
    pub fn is_caret(&self) -> bool {
        self.width.min(self.height) <= 4 && self.width.max(self.height) <= 64
    }

    /// Whether the rectangle lies wholly inside `other`.
    pub fn within(&self, other: &Rect) -> bool {
        self.x >= other.x
            && self.y >= other.y
            && self.x + self.width <= other.x + other.width
            && self.y + self.height <= other.y + other.height
    }
}

/// How a frame's pixels are laid out in memory, four bytes each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PixelFormat {
    /// Bytes B, G, R, X (`XRGB8888` and `ARGB8888`, little-endian).
    Bgrx,
    /// Bytes R, G, B, X (`XBGR8888` and `ABGR8888`).
    Rgbx,
}

impl PixelFormat {
    /// The shm formats we can read, most preferred first.
    const SHM: [(wl_shm::Format, PixelFormat); 4] = [
        (wl_shm::Format::Xrgb8888, PixelFormat::Bgrx),
        (wl_shm::Format::Argb8888, PixelFormat::Bgrx),
        (wl_shm::Format::Xbgr8888, PixelFormat::Rgbx),
        (wl_shm::Format::Abgr8888, PixelFormat::Rgbx),
    ];
}

/// A screen while it is waited for to be still ([`Session::settle`]).
#[derive(Debug)]
struct Settling {
    started: Instant,
    /// The last change that counts.
    since: Instant,
    /// Where changes don't count.
    ignored: Vec<Rect>,
    changes: Vec<(Duration, Rect)>,
}

impl Settling {
    /// Notes what changed in `frame` since `latest`; false when nothing did.
    fn took(
        &mut self,
        frame: &Frame,
        latest: &Frame,
        ignore: &mut dyn FnMut() -> Vec<Rect>,
    ) -> bool {
        let Some(rect) = frame.changed_since(latest) else {
            return false;
        };
        let counts = |r: &Rect| !r.is_caret();
        let mut outside = frame.changed_outside(latest, &self.ignored);
        if outside.as_ref().is_some_and(counts) {
            let now = ignore();
            if now != self.ignored {
                self.ignored = now;
                outside = frame.changed_outside(latest, &self.ignored);
            }
        }
        self.changes.push((
            frame.captured.duration_since(self.started),
            outside.unwrap_or(rect),
        ));
        if outside.as_ref().is_some_and(counts) {
            self.since = frame.captured;
        }
        true
    }

    /// Whether what was ignored has gone from somewhere since it was asked for, as when it closed or
    /// got smaller: changes there weren't counted, so the screen has to be still from `now` on.
    fn uncovered(&mut self, ignore: &mut dyn FnMut() -> Vec<Rect>, now: Instant) -> bool {
        let before = std::mem::replace(&mut self.ignored, ignore());
        let there = |r: &Rect| self.ignored.iter().any(|i| r.within(i));
        let uncovered = !before.iter().all(there);
        if uncovered {
            self.since = now;
        }
        uncovered
    }
}

/// The first of the frames `next` gives that differs from `held`: the compositor may copy a window
/// again without anything new in it. `None` when there are no more.
fn changed(held: &Frame, mut next: impl FnMut() -> Result<Option<Frame>>) -> Result<Option<Frame>> {
    while let Some(frame) = next()? {
        if frame.changed_since(held).is_some() {
            return Ok(Some(frame));
        }
    }
    Ok(None)
}

/// One captured frame of an output.
#[derive(Clone)]
pub struct Frame {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// When the frame was ready, as this process saw it.
    pub captured: Instant,
    /// Whether the output is rotated or flipped; the pixels are as the output scans them out.
    pub transformed: bool,
    format: PixelFormat,
    stride: u32,
    data: Vec<u8>,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

impl Frame {
    /// The pixels as packed RGB rows, top to bottom.
    pub fn rgb(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.width as usize * self.height as usize * 3);
        for row in self.rows() {
            for px in row {
                match self.format {
                    PixelFormat::Bgrx => out.extend_from_slice(&[px[2], px[1], px[0]]),
                    PixelFormat::Rgbx => out.extend_from_slice(&px[..3]),
                }
            }
        }
        out
    }

    /// The pixels scaled down to fit `max_width` × `max_height`, keeping the aspect ratio, as
    /// packed RGB rows with their size. Each pixel is the average of the area it covers. A frame
    /// that already fits is returned at its size.
    pub fn rgb_scaled(&self, max_width: u32, max_height: u32) -> (u32, u32, Vec<u8>) {
        let scale = (f64::from(max_width) / f64::from(self.width))
            .min(f64::from(max_height) / f64::from(self.height))
            .min(1.0);
        let width = ((f64::from(self.width) * scale).round() as u32).max(1);
        let height = ((f64::from(self.height) * scale).round() as u32).max(1);
        if (width, height) == (self.width, self.height) {
            return (width, height, self.rgb());
        }
        let rows: Vec<&[[u8; 4]]> = self.rows().collect();
        let (r, g, b) = match self.format {
            PixelFormat::Bgrx => (2, 1, 0),
            PixelFormat::Rgbx => (0, 1, 2),
        };
        let mut out = Vec::with_capacity(width as usize * height as usize * 3);
        for dy in 0..height {
            let y0 = (dy as u64 * self.height as u64 / height as u64) as usize;
            let y1 = (((dy + 1) as u64 * self.height as u64 / height as u64) as usize).max(y0 + 1);
            for dx in 0..width {
                let x0 = (dx as u64 * self.width as u64 / width as u64) as usize;
                let x1 =
                    (((dx + 1) as u64 * self.width as u64 / width as u64) as usize).max(x0 + 1);
                let mut sum = [0u32; 3];
                for row in &rows[y0..y1] {
                    for px in &row[x0..x1] {
                        sum[0] += u32::from(px[r]);
                        sum[1] += u32::from(px[g]);
                        sum[2] += u32::from(px[b]);
                    }
                }
                let n = ((y1 - y0) * (x1 - x0)) as u32;
                out.extend(sum.map(|c| ((c + n / 2) / n) as u8));
            }
        }
        (width, height, out)
    }

    /// The part of the frame inside `area`, cut to what the frame has; `None` when that is
    /// nothing.
    pub fn crop(&self, area: Rect) -> Option<Frame> {
        let width = area.width.min(self.width.checked_sub(area.x)?);
        let height = area.height.min(self.height.checked_sub(area.y)?);
        if width == 0 || height == 0 {
            return None;
        }
        let (left, top) = (area.x as usize, area.y as usize);
        let data = self
            .rows()
            .skip(top)
            .take(height as usize)
            .flat_map(|row| row[left..left + width as usize].iter().flatten().copied())
            .collect();
        Some(Frame {
            width,
            height,
            captured: self.captured,
            transformed: self.transformed,
            format: self.format,
            stride: width * 4,
            data,
        })
    }

    /// A frame of packed RGB rows, for tests: `width` × `height` of them.
    pub fn from_rgb(width: u32, height: u32, rgb: &[u8]) -> Frame {
        Frame {
            width,
            height,
            captured: Instant::now(),
            transformed: false,
            format: PixelFormat::Rgbx,
            stride: width * 4,
            data: rgb
                .as_chunks()
                .0
                .iter()
                .flat_map(|&[r, g, b]| [r, g, b, 255])
                .collect(),
        }
    }

    /// Fills `area` with `colour` (red, green, blue), as far as the frame goes.
    pub fn cover(&mut self, area: Rect, colour: [u8; 3]) {
        let pixel = self.pixel(colour);
        self.fill(area, |_, _| pixel);
    }

    /// Draws `picture`, stretched to `place`, on the part of it that lies in `area`.
    pub fn draw(&mut self, picture: &Frame, place: Rect, area: Rect) {
        if place.width == 0 || place.height == 0 || picture.width == 0 || picture.height == 0 {
            return;
        }
        let left = area.x.max(place.x);
        let top = area.y.max(place.y);
        let right = (area.x.saturating_add(area.width)).min(place.x + place.width);
        let bottom = (area.y.saturating_add(area.height)).min(place.y + place.height);
        if left >= right || top >= bottom {
            return;
        }
        let part = Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        };
        let same = self.format == picture.format;
        let rows: Vec<&[[u8; 4]]> = picture.rows().collect();
        let from = |at: u32, start: u32, length: u32, pixels: u32| {
            (u64::from(at - start) * u64::from(pixels) / u64::from(length)) as usize
        };
        self.fill(part, |x, y| {
            let row = rows[from(y, place.y, place.height, picture.height)];
            let px = row[from(x, place.x, place.width, picture.width)];
            if same {
                px
            } else {
                [px[2], px[1], px[0], px[3]]
            }
        });
    }

    /// `colour` as this frame's pixels have it.
    fn pixel(&self, [r, g, b]: [u8; 3]) -> [u8; 4] {
        match self.format {
            PixelFormat::Bgrx => [b, g, r, 255],
            PixelFormat::Rgbx => [r, g, b, 255],
        }
    }

    /// Sets the pixels in `area`, as far as the frame goes, to what `pixel` gives for each place.
    fn fill(&mut self, area: Rect, pixel: impl Fn(u32, u32) -> [u8; 4]) {
        let right = area.x.saturating_add(area.width).min(self.width);
        let bottom = area.y.saturating_add(area.height).min(self.height);
        for y in area.y..bottom {
            for x in area.x..right {
                let at = y as usize * self.stride as usize + x as usize * 4;
                self.data[at..at + 4].copy_from_slice(&pixel(x, y));
            }
        }
    }

    /// The smallest rectangle holding every pixel that differs from `earlier`, or `None` when the
    /// frames are the same. Frames of different sizes differ everywhere.
    pub fn changed_since(&self, earlier: &Frame) -> Option<Rect> {
        self.changed_outside(earlier, &[])
    }

    /// As [`Frame::changed_since`], for the pixels outside `ignore`'s rectangles only. Two
    /// surfaces to ignore that change in the same frame, far apart, would otherwise give one
    /// rectangle around both that lies within neither.
    pub fn changed_outside(&self, earlier: &Frame, ignore: &[Rect]) -> Option<Rect> {
        let whole = Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        };
        if (self.width, self.height, self.format) != (earlier.width, earlier.height, earlier.format)
        {
            return Some(whole);
        }
        let (mut left, mut right) = (u32::MAX, 0);
        let (mut top, mut bottom) = (u32::MAX, 0);
        let colour = |p: &[u8; 4], q: &[u8; 4]| p[..3] != q[..3];
        // The columns ignored on the current row.
        let mut skipped: Vec<(usize, usize)> = Vec::new();
        for (y, (a, b)) in self.rows().zip(earlier.rows()).enumerate() {
            let y = y as u32;
            skipped.clear();
            skipped.extend(
                ignore
                    .iter()
                    .filter(|r| r.y <= y && y < r.y + r.height)
                    .map(|r| (r.x as usize, (r.x + r.width) as usize)),
            );
            let counts = |(x, (p, q)): (usize, (&[u8; 4], &[u8; 4]))| {
                colour(p, q) && !skipped.iter().any(|&(from, to)| from <= x && x < to)
            };
            let Some(first) = a.iter().zip(b).enumerate().position(counts) else {
                continue;
            };
            let last = a
                .iter()
                .zip(b)
                .enumerate()
                .rposition(counts)
                .unwrap_or(first);
            top = top.min(y);
            bottom = y;
            left = left.min(first as u32);
            right = right.max(last as u32);
        }
        (top != u32::MAX).then(|| Rect {
            x: left,
            y: top,
            width: right - left + 1,
            height: bottom - top + 1,
        })
    }

    /// The rows of pixels, without the padding at the end of each line.
    fn rows(&self) -> impl Iterator<Item = &[[u8; 4]]> {
        let width = self.width as usize;
        self.data
            .chunks_exact(self.stride as usize)
            .map(move |line| &line.as_chunks::<4>().0[..width])
    }
}

/// A capture session on one output.
pub struct Capture {
    key: u32,
    output: String,
    source: ExtImageCaptureSourceV1,
    session: ExtImageCopyCaptureSessionV1,
    buffer: Option<ShmBuffer>,
    pending: Option<(u32, ExtImageCopyCaptureFrameV1)>,
    /// How see-through each pixel is comes with it.
    clear: bool,
}

/// A frame in the memory the compositor wrote it to, which another process can be given.
#[derive(Debug)]
pub struct Shared {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bytes from one row to the next.
    pub stride: u32,
    /// Whether a pixel is blue, green, red and the rest, or else red, green, blue and the rest. The rest is how
    /// opaque it is where that was asked for ([`Capture::keep_clear`]), the colours then multiplied by it.
    pub bgr: bool,
    /// The memory.
    pub file: File,
}

impl std::fmt::Debug for Capture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Capture")
            .field("output", &self.output)
            .finish_non_exhaustive()
    }
}

impl Capture {
    /// What this captures: an output's name, or `window <identifier>`.
    pub fn output(&self) -> &str {
        &self.output
    }

    /// Has the frames say how see-through each pixel is, as in a window with a clear ground.
    pub fn keep_clear(mut self) -> Capture {
        self.clear = true;
        self
    }
}

/// A window as the compositor lists it to capture clients (`ext-foreign-toplevel-list`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Toplevel {
    /// The compositor's identifier for it, unique while it is mapped.
    pub identifier: String,
    /// Its application ID (Hyprland's window class).
    pub app_id: String,
    /// Its title.
    pub title: String,
}

/// A window's handle and what it was told.
#[derive(Debug)]
pub(crate) struct ToplevelHandle {
    handle: ExtForeignToplevelHandleV1,
    info: Toplevel,
    closed: bool,
}

/// The globals window capture needs besides [`Globals`], bound on first use.
#[derive(Debug)]
pub(crate) struct WindowGlobals {
    /// Kept bound: the compositor tells it each window that maps.
    _list: ExtForeignToplevelListV1,
    sources: ExtForeignToplevelImageCaptureSourceManagerV1,
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some((_, frame)) = self.pending.take() {
            frame.destroy();
        }
        if let Some(buffer) = self.buffer.take() {
            buffer.buffer.destroy();
        }
        self.session.destroy();
        self.source.destroy();
    }
}

/// A buffer in shared memory, with the file to read it back from.
struct ShmBuffer {
    file: File,
    buffer: WlBuffer,
    width: u32,
    height: u32,
    stride: u32,
    format: PixelFormat,
}

/// An output as the compositor announced it.
#[derive(Debug)]
pub(crate) struct Output {
    global: u32,
    wl: WlOutput,
    name: Option<String>,
}

/// What capture sessions and frames have been told.
#[derive(Debug, Default)]
pub(crate) struct CaptureState {
    next_key: u32,
    sessions: BTreeMap<u32, SessionState>,
    frames: BTreeMap<u32, FrameState>,
}

impl CaptureState {
    fn key(&mut self) -> u32 {
        self.next_key += 1;
        self.next_key
    }
}

#[derive(Debug, Default)]
struct SessionState {
    pending: Constraints,
    current: Option<Constraints>,
    stopped: bool,
}

#[derive(Debug, Default, Clone)]
struct Constraints {
    width: u32,
    height: u32,
    shm_formats: Vec<wl_shm::Format>,
}

#[derive(Debug, Default)]
struct FrameState {
    transformed: bool,
    outcome: Option<std::result::Result<(), WEnum<FailureReason>>>,
}

/// The globals capture needs, bound on first use.
#[derive(Debug)]
pub(crate) struct Globals {
    shm: WlShm,
    sources: ExtOutputImageCaptureSourceManagerV1,
    manager: ExtImageCopyCaptureManagerV1,
}

/// How often [`Session::settle`] asks whether to go on.
const GOES_ON: Duration = Duration::from_millis(50);

impl Session {
    /// The names of the outputs (`DP-1`, `Virtual-1`, ...), as the compositor names them.
    pub fn outputs(&mut self) -> Result<Vec<String>> {
        let handle = self.queue.handle();
        let globals = self.globals.contents().clone_list();
        let present: Vec<u32> = globals
            .iter()
            .filter(|g| g.interface == "wl_output")
            .map(|g| g.name)
            .collect();
        self.state.outputs.retain(|o| {
            let keep = present.contains(&o.global);
            if !keep && o.wl.version() >= 3 {
                o.wl.release();
            }
            keep
        });
        let mut bound = false;
        for global in globals.iter().filter(|g| g.interface == "wl_output") {
            if self.state.outputs.iter().any(|o| o.global == global.name) {
                continue;
            }
            if global.version < 4 {
                return Err(Error::MissingProtocol("wl_output version 4 (output names)"));
            }
            let wl = self.globals.registry().bind::<WlOutput, _, _>(
                global.name,
                4,
                &handle,
                global.name,
            );
            self.state.outputs.push(Output {
                global: global.name,
                wl,
                name: None,
            });
            bound = true;
        }
        if bound {
            self.roundtrip()?;
        }
        Ok(self
            .state
            .outputs
            .iter()
            .filter_map(|o| o.name.clone())
            .collect())
    }

    /// Starts capturing the output named `output`, with the pointer drawn in when `cursor`.
    pub fn capture(&mut self, output: &str, cursor: bool) -> Result<Capture> {
        let names = self.outputs()?;
        let wl = self
            .state
            .outputs
            .iter()
            .find(|o| o.name.as_deref() == Some(output))
            .map(|o| o.wl.clone())
            .ok_or_else(|| Error::NoOutput {
                name: output.to_owned(),
                known: names,
            })?;
        let globals = self.capture_globals()?;
        let (sources, manager) = (globals.sources.clone(), globals.manager.clone());
        let handle = self.queue.handle();
        let key = self.state.capture.key();
        self.state
            .capture
            .sessions
            .insert(key, SessionState::default());
        let source = sources.create_source(&wl, &handle, ());
        let options = if cursor {
            Options::PaintCursors
        } else {
            Options::empty()
        };
        let session = manager.create_session(&source, options, &handle, key);
        Ok(Capture {
            key,
            output: output.to_owned(),
            source,
            session,
            buffer: None,
            pending: None,
            clear: false,
        })
    }

    /// The windows there are, as the compositor lists them to capture clients.
    pub fn toplevels(&mut self) -> Result<Vec<Toplevel>> {
        if self.windows.is_none() {
            let handle = self.queue.handle();
            let list = self
                .globals
                .bind::<ExtForeignToplevelListV1, _, _>(&handle, 1..=1, ())
                .map_err(|_| Error::MissingProtocol("ext_foreign_toplevel_list_v1"))?;
            let sources = self
                .globals
                .bind::<ExtForeignToplevelImageCaptureSourceManagerV1, _, _>(&handle, 1..=1, ())
                .map_err(|_| {
                    Error::MissingProtocol("ext_foreign_toplevel_image_capture_source_manager_v1")
                })?;
            self.windows = Some(WindowGlobals {
                _list: list,
                sources,
            });
        }
        // Each window comes with its identifier, title and app ID at once; one roundtrip has
        // them all.
        self.roundtrip()?;
        self.state.toplevels.retain(|t| {
            if t.closed {
                t.handle.destroy();
            }
            !t.closed
        });
        Ok(self
            .state
            .toplevels
            .iter()
            .map(|t| t.info.clone())
            .collect())
    }

    /// Starts capturing the window with `identifier` (see [`Session::toplevels`]), with the
    /// pointer drawn in when `cursor`.
    pub fn capture_window(&mut self, identifier: &str, cursor: bool) -> Result<Capture> {
        self.toplevels()?;
        let toplevel = self
            .state
            .toplevels
            .iter()
            .find(|t| t.info.identifier == identifier)
            .map(|t| t.handle.clone())
            .ok_or_else(|| Error::NoWindow(identifier.to_owned()))?;
        let manager = self.capture_globals()?.manager.clone();
        let sources = self
            .windows
            .as_ref()
            .expect("bound by toplevels")
            .sources
            .clone();
        let handle = self.queue.handle();
        let key = self.state.capture.key();
        self.state
            .capture
            .sessions
            .insert(key, SessionState::default());
        let source = sources.create_source(&toplevel, &handle, ());
        let options = if cursor {
            Options::PaintCursors
        } else {
            Options::empty()
        };
        let session = manager.create_session(&source, options, &handle, key);
        Ok(Capture {
            key,
            output: format!("window {identifier}"),
            source,
            session,
            buffer: None,
            pending: None,
            clear: false,
        })
    }

    /// Waits for the output's next frame. Returns `None` when `deadline` passes first; the frame
    /// stays requested, so the next call keeps waiting for the same one.
    pub fn next_frame(
        &mut self,
        capture: &mut Capture,
        deadline: Option<Instant>,
    ) -> Result<Option<Frame>> {
        let Some(transformed) = self.await_frame(capture, deadline)? else {
            return Ok(None);
        };
        let buffer = capture.buffer.as_ref().expect("a buffer is attached");
        let mut data = vec![0; buffer.stride as usize * buffer.height as usize];
        buffer.file.read_exact_at(&mut data, 0).map_err(Error::Io)?;
        Ok(Some(Frame {
            width: buffer.width,
            height: buffer.height,
            captured: Instant::now(),
            transformed,
            format: buffer.format,
            stride: buffer.stride,
            data,
        }))
    }

    /// As [`Session::next_frame`], but the frame stays in the memory it was written to, which nothing writes to
    /// any more.
    pub fn next_shared(
        &mut self,
        capture: &mut Capture,
        deadline: Option<Instant>,
    ) -> Result<Option<Shared>> {
        let Some(transformed) = self.await_frame(capture, deadline)? else {
            return Ok(None);
        };
        if transformed {
            let what = &capture.output;
            return Err(Error::CaptureFailed(format!("{what}: it came turned")));
        }
        let buffer = capture.buffer.take().expect("a buffer is attached");
        buffer.buffer.destroy();
        Ok(Some(Shared {
            width: buffer.width,
            height: buffer.height,
            stride: buffer.stride,
            bgr: buffer.format == PixelFormat::Bgrx,
            file: buffer.file,
        }))
    }

    /// Waits until the next frame is in the buffer, and says whether it is turned.
    fn await_frame(
        &mut self,
        capture: &mut Capture,
        deadline: Option<Instant>,
    ) -> Result<Option<bool>> {
        loop {
            if capture.pending.is_none() {
                let key = capture.key;
                let known = self.dispatch_until(deadline, |state| {
                    let session = &state.capture.sessions[&key];
                    session.stopped || session.current.is_some()
                })?;
                if !known {
                    return Ok(None);
                }
                self.request_frame(capture)?;
            }
            let (key, _) = capture.pending.as_ref().expect("a frame is requested");
            let key = *key;
            let finished = self.dispatch_until(deadline, |state| {
                state.capture.frames[&key].outcome.is_some()
            })?;
            if !finished {
                return Ok(None);
            }
            let (_, frame) = capture.pending.take().expect("a frame is requested");
            frame.destroy();
            let state = self
                .state
                .capture
                .frames
                .remove(&key)
                .expect("frames are tracked");
            match state.outcome.expect("the frame finished") {
                Ok(()) => return Ok(Some(state.transformed)),
                // The output changed size or format: take the new constraints and ask again.
                Err(WEnum::Value(FailureReason::BufferConstraints)) => continue,
                Err(WEnum::Value(FailureReason::Stopped)) => {
                    return Err(Error::CaptureStopped(capture.output.clone()));
                }
                Err(reason) => {
                    return Err(Error::CaptureFailed(format!(
                        "{}: compositor gave reason {reason:?}",
                        capture.output
                    )));
                }
            }
        }
    }

    /// Waits for a frame that shows something else than `held`, the last one of `capture`. `None`
    /// when `deadline` passes first.
    pub fn next_change(
        &mut self,
        capture: &mut Capture,
        held: &Frame,
        deadline: Instant,
    ) -> Result<Option<Frame>> {
        changed(held, || self.next_frame(capture, Some(deadline)))
    }

    /// Collects the frame asked for earlier, if it arrives by `deadline`, without asking for
    /// another. Frames cost a full copy of the screen, so a caller that only keeps up (and asks
    /// with [`Session::next_frame`] when it needs the screen) pays nothing while it idles. With
    /// no frame asked for, it reads the compositor's other events until `deadline`.
    pub fn collect(&mut self, capture: &mut Capture, deadline: Instant) -> Result<Option<Frame>> {
        if capture.pending.is_none() {
            self.dispatch_until(Some(deadline), |_| false)?;
            return Ok(None);
        }
        self.next_frame(capture, Some(deadline))
    }

    /// Takes frames until the screen has been still for `quiet`, and returns the last one. Gives
    /// up with the latest frame after `timeout`. The second value says whether it settled.
    ///
    /// A text cursor that blinks or fades (GTK 4 fades it in steps every few milliseconds) would
    /// keep the screen from ever being still, so a change no bigger than a cursor is kept in
    /// `changes` but does not restart the quiet time: see [`Rect::is_caret`]. Nor do changes
    /// inside the rectangles `ignore` gives (in buffer pixels): the caller's own surfaces, such as
    /// indicators that animate while the caller works. Only what changed outside them counts, and
    /// `changes` then has that part. `ignore` is asked at the start, and again when a change
    /// counts, as a surface to ignore may have come up since, and before the screen counts as still:
    /// where one has gone from, moved or not, there may be something new, which then has to be still
    /// too.
    ///
    /// `held` is the last frame this capture delivered, if the caller kept it. Frames come only
    /// when the screen changes, so on a still screen none may come at all: then `held` is what
    /// is on screen. Without it, settling waits for a first frame.
    ///
    /// `go_on` is asked again and again: without it, it ends as after `timeout`.
    pub fn settle(
        &mut self,
        capture: &mut Capture,
        quiet: Duration,
        timeout: Duration,
        held: Option<Frame>,
        ignore: &mut dyn FnMut() -> Vec<Rect>,
        go_on: &dyn Fn() -> bool,
    ) -> Result<Settled> {
        let started = Instant::now();
        let ignored = ignore();
        let end = started + timeout;
        let mut held = held;
        while held.is_none() && Instant::now() < end && go_on() {
            held = self.next_frame(capture, Some(end.min(Instant::now() + GOES_ON)))?;
        }
        let Some(mut latest) = held else {
            return Err(Error::CaptureFailed(format!(
                "{}: no frame",
                capture.output
            )));
        };
        // The last change that counts: a held frame from long ago says nothing about the time
        // since the caller acted, so quiet time starts no earlier than now.
        let since = latest.captured.max(started);
        let mut settling = Settling {
            started,
            since,
            ignored,
            changes: Vec::new(),
        };
        loop {
            let now = Instant::now();
            let still_at = settling.since + quiet;
            let still = still_at <= now && !settling.uncovered(ignore, now);
            if still || now >= end || !go_on() {
                return Ok(Settled {
                    frame: latest,
                    still,
                    changes: settling.changes,
                });
            }
            let still_at = settling.since + quiet;
            // A frame with the same pixels (the compositor rendered for another reason), or
            // none by the time the screen would count as still: either way, look again.
            let look = still_at.min(end).min(now + GOES_ON);
            if let Some(frame) = self.next_frame(capture, Some(look))?
                && settling.took(&frame, &latest, ignore)
            {
                latest = frame;
            }
        }
    }

    fn request_frame(&mut self, capture: &mut Capture) -> Result<()> {
        let session = &self.state.capture.sessions[&capture.key];
        if session.stopped {
            return Err(Error::CaptureStopped(capture.output.clone()));
        }
        let constraints = session.current.clone().expect("constraints are known");
        let clear = [wl_shm::Format::Argb8888, wl_shm::Format::Abgr8888];
        let format = PixelFormat::SHM
            .iter()
            .filter(|(shm, _)| !capture.clear || clear.contains(shm))
            .find(|(shm, _)| constraints.shm_formats.contains(shm))
            .copied()
            .ok_or_else(|| {
                Error::CaptureFailed(format!(
                    "{}: no shared-memory format we read (offered: {:?})",
                    capture.output, constraints.shm_formats
                ))
            })?;
        let fits = capture.buffer.as_ref().is_some_and(|b| {
            (b.width, b.height, b.format) == (constraints.width, constraints.height, format.1)
        });
        if !fits {
            if let Some(old) = capture.buffer.take() {
                old.buffer.destroy();
            }
            capture.buffer = Some(self.shm_buffer(&constraints, format)?);
        }
        let buffer = capture.buffer.as_ref().expect("a buffer fits");
        let handle = self.queue.handle();
        let key = self.state.capture.key();
        self.state.capture.frames.insert(key, FrameState::default());
        let frame = capture.session.create_frame(&handle, key);
        frame.attach_buffer(&buffer.buffer);
        frame.damage_buffer(0, 0, buffer.width as i32, buffer.height as i32);
        frame.capture();
        capture.pending = Some((key, frame));
        Ok(())
    }

    fn shm_buffer(
        &mut self,
        constraints: &Constraints,
        (shm_format, format): (wl_shm::Format, PixelFormat),
    ) -> Result<ShmBuffer> {
        let shm = self.capture_globals()?.shm.clone();
        let stride = constraints.width * 4;
        let size = stride as usize * constraints.height as usize;
        let size_i32 = i32::try_from(size)
            .map_err(|_| Error::CaptureFailed("the frame is too large".into()))?;
        let fd =
            memfd_create("skyarch-frame", MemfdFlags::CLOEXEC).map_err(|e| Error::Io(e.into()))?;
        let file = File::from(fd);
        file.set_len(size as u64).map_err(Error::Io)?;
        let handle = self.queue.handle();
        let pool = shm.create_pool(file.as_fd(), size_i32, &handle, ());
        let buffer = pool.create_buffer(
            0,
            constraints.width as i32,
            constraints.height as i32,
            stride as i32,
            shm_format,
            &handle,
            (),
        );
        // The buffer keeps the memory; the pool isn't needed past this.
        pool.destroy();
        Ok(ShmBuffer {
            file,
            buffer,
            width: constraints.width,
            height: constraints.height,
            stride,
            format,
        })
    }

    fn capture_globals(&mut self) -> Result<&Globals> {
        if self.capture.is_none() {
            let handle = self.queue.handle();
            let shm = self
                .globals
                .bind::<WlShm, _, _>(&handle, 1..=1, ())
                .map_err(|_| Error::MissingProtocol("wl_shm"))?;
            let sources = self
                .globals
                .bind::<ExtOutputImageCaptureSourceManagerV1, _, _>(&handle, 1..=1, ())
                .map_err(|_| {
                    Error::MissingProtocol("ext_output_image_capture_source_manager_v1")
                })?;
            let manager = self
                .globals
                .bind::<ExtImageCopyCaptureManagerV1, _, _>(&handle, 1..=1, ())
                .map_err(|_| Error::MissingProtocol("ext_image_copy_capture_manager_v1"))?;
            self.capture = Some(Globals {
                shm,
                sources,
                manager,
            });
        }
        Ok(self.capture.as_ref().expect("bound above"))
    }

    /// Dispatches events until `done` holds (true) or `deadline` passes (false).
    pub(crate) fn dispatch_until(
        &mut self,
        deadline: Option<Instant>,
        mut done: impl FnMut(&State) -> bool,
    ) -> Result<bool> {
        let wayland = |e: &dyn std::fmt::Display| Error::Wayland(e.to_string());
        loop {
            self.queue
                .dispatch_pending(&mut self.state)
                .map_err(|e| wayland(&e))?;
            if done(&self.state) {
                return Ok(true);
            }
            self.connection.flush().map_err(|e| wayland(&e))?;
            let Some(guard) = self.queue.prepare_read() else {
                continue;
            };
            // A deadline already past still polls once, without waiting, so events that have
            // arrived are read.
            let timeout = deadline.map(|deadline| {
                let left = deadline.saturating_duration_since(Instant::now());
                Timespec {
                    tv_sec: left.as_secs() as i64,
                    tv_nsec: i64::from(left.subsec_nanos()),
                }
            });
            let readable = {
                let fd = guard.connection_fd();
                let mut fds = [PollFd::new(&fd, PollFlags::IN | PollFlags::ERR)];
                loop {
                    match poll(&mut fds, timeout.as_ref()) {
                        Err(rustix::io::Errno::INTR) => continue,
                        Err(e) => return Err(Error::Io(e.into())),
                        Ok(n) => break n > 0,
                    }
                }
            };
            if !readable {
                // Only a timeout ends a poll with nothing to read.
                return Ok(false);
            }
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(wayland(&e)),
            }
        }
    }
}

impl Dispatch<WlOutput, u32> for State {
    fn event(
        state: &mut State,
        _: &WlOutput,
        event: wl_output::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if let wl_output::Event::Name { name } = event
            && let Some(output) = state.outputs.iter_mut().find(|o| o.global == *global)
        {
            output.name = Some(name);
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, u32> for State {
    fn event(
        state: &mut State,
        _: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        key: &u32,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        use ext_image_copy_capture_session_v1::Event;
        let Some(session) = state.capture.sessions.get_mut(key) else {
            return;
        };
        match event {
            Event::BufferSize { width, height } => {
                session.pending.width = width;
                session.pending.height = height;
            }
            Event::ShmFormat {
                format: WEnum::Value(format),
            } => session.pending.shm_formats.push(format),
            Event::Done => session.current = Some(std::mem::take(&mut session.pending)),
            Event::Stopped => session.stopped = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, u32> for State {
    fn event(
        state: &mut State,
        _: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        key: &u32,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        use ext_image_copy_capture_frame_v1::Event;
        let Some(frame) = state.capture.frames.get_mut(key) else {
            return;
        };
        match event {
            Event::Transform { transform } => {
                frame.transformed = transform != WEnum::Value(wl_output::Transform::Normal);
            }
            Event::Ready => frame.outcome = Some(Ok(())),
            Event::Failed { reason } => frame.outcome = Some(Err(reason)),
            _ => {}
        }
    }
}

delegate_noop!(State: ignore WlShm);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: ignore WlBuffer);
delegate_noop!(State: ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(State: ExtImageCaptureSourceV1);
delegate_noop!(State: ExtImageCopyCaptureManagerV1);
delegate_noop!(State: ExtForeignToplevelImageCaptureSourceManagerV1);

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    fn event(
        state: &mut State,
        _: &ExtForeignToplevelListV1,
        event: ext_foreign_toplevel_list_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if let ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel } = event {
            state.toplevels.push(ToplevelHandle {
                handle: toplevel,
                info: Toplevel::default(),
                closed: false,
            });
        }
    }

    event_created_child!(State, ExtForeignToplevelListV1, [
        ext_foreign_toplevel_list_v1::EVT_TOPLEVEL_OPCODE => (ExtForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut State,
        handle: &ExtForeignToplevelHandleV1,
        event: ext_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        use ext_foreign_toplevel_handle_v1::Event;
        let Some(toplevel) = state.toplevels.iter_mut().find(|t| &t.handle == handle) else {
            return;
        };
        match event {
            Event::Identifier { identifier } => toplevel.info.identifier = identifier,
            Event::AppId { app_id } => toplevel.info.app_id = app_id,
            Event::Title { title } => toplevel.info.title = title,
            Event::Closed => toplevel.closed = true,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_cursor_sized_changes_are_carets() {
        let rect = |width, height| Rect {
            x: 10,
            y: 10,
            width,
            height,
        };
        // A GTK 4 text cursor, and one lying down.
        assert!(rect(2, 25).is_caret());
        assert!(rect(25, 2).is_caret());
        // A page-load bar, a typed letter, a spinner.
        assert!(!rect(1280, 3).is_caret());
        assert!(!rect(12, 25).is_caret());
        assert!(!rect(16, 16).is_caret());
    }

    #[test]
    fn a_change_is_within_an_area_only_wholly() {
        let bar = Rect {
            x: 0,
            y: 0,
            width: 2560,
            height: 38,
        };
        let dot = Rect {
            x: 1143,
            y: 14,
            width: 7,
            height: 7,
        };
        // The bar's pulsing dot, and a change that spans the bar and the page below it.
        assert!(dot.within(&bar));
        assert!(!Rect { height: 100, ..dot }.within(&bar));
    }

    #[test]
    fn a_crop_is_the_part_the_frame_has() {
        let area = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let whole = frame(20, 10, |x, y| [x as u8, y as u8, 0, 0]);
        let part = whole.crop(area(15, 4, 10, 3)).unwrap();
        assert_eq!((part.width, part.height), (5, 3));
        assert_eq!(part.rgb()[..3], [0, 4, 15]);
        assert!(whole.crop(area(20, 0, 5, 5)).is_none());
        // What changed elsewhere isn't in it.
        let later = frame(20, 10, |x, y| [x as u8, y as u8, u8::from(x < 5), 0]);
        assert!(later.changed_since(&whole).is_some());
        let later = later.crop(area(15, 4, 10, 3)).unwrap();
        assert!(later.changed_since(&part).is_none());
    }

    fn frame(width: u32, height: u32, fill: impl Fn(u32, u32) -> [u8; 4]) -> Frame {
        let stride = width * 4 + 8; // padding, as real buffers may have
        let mut data = vec![0xee; (stride * height) as usize];
        for y in 0..height {
            for x in 0..width {
                let at = (y * stride + x * 4) as usize;
                data[at..at + 4].copy_from_slice(&fill(x, y));
            }
        }
        Frame {
            width,
            height,
            captured: Instant::now(),
            transformed: false,
            format: PixelFormat::Bgrx,
            stride,
            data,
        }
    }

    #[test]
    fn a_covered_area_keeps_nothing_of_what_was_there() {
        let area = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let before = frame(4, 3, |x, y| [x as u8, y as u8, 9, 0]);
        let mut covered = before.clone();
        covered.cover(area(1, 1, 2, 9), [1, 2, 3]);
        for (i, &px) in covered.rgb().as_chunks::<3>().0.iter().enumerate() {
            let (x, y) = (i as u32 % 4, i as u32 / 4);
            let was = [9, y as u8, x as u8];
            let inside = (1..3).contains(&x) && y >= 1;
            assert_eq!(px, if inside { [1, 2, 3] } else { was }, "{x}, {y}");
        }
        // Off the frame, or of no size, is nothing.
        let mut same = before.clone();
        same.cover(area(4, 0, 5, 5), [1; 3]);
        same.cover(area(u32::MAX, 0, u32::MAX, 5), [1; 3]);
        same.cover(area(0, 0, 0, 3), [1; 3]);
        assert_eq!(same.rgb(), before.rgb());
    }

    #[test]
    fn a_picture_is_drawn_in_its_place_only_where_asked() {
        let area = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let mut screen = frame(4, 2, |_, _| [0; 4]);
        // Twice as large as its place: every other pixel of it.
        let mut window = frame(4, 4, |x, y| [10 * x as u8 + y as u8, 0, 7, 0]);
        window.format = PixelFormat::Rgbx;
        screen.draw(&window, area(1, 0, 2, 2), area(2, 0, 9, 1));
        let rgb = screen.rgb();
        let lit: Vec<usize> = (0..8).filter(|i| rgb[i * 3..][..3] != [0; 3]).collect();
        assert_eq!(lit, [2]);
        assert_eq!(rgb[2 * 3..][..3], [20, 0, 7]);
    }

    #[test]
    fn a_new_picture_is_one_that_differs() {
        let plain = |c: u8| frame(8, 8, |_, _| [c; 4]);
        let held = plain(1);
        // A window woken: copied again as it was, then as it draws itself.
        let mut frames = vec![plain(1), plain(1), plain(2), plain(3)].into_iter();
        let new = changed(&held, || Ok(frames.next())).unwrap();
        assert!(new.unwrap().changed_since(&plain(2)).is_none());
        // It draws nothing new before the time is up.
        let mut frames = vec![plain(1)].into_iter();
        assert!(changed(&held, || Ok(frames.next())).unwrap().is_none());
    }

    #[test]
    fn what_moves_in_an_ignored_place_is_not_waited_for() {
        let chat = |x, width| Rect {
            x,
            y: 2,
            width,
            height: 20,
        };
        // A pinned chat with its dot over a page, all the rest of the picture.
        let shot = |chat: Rect, dot: u8, page: u8| {
            frame(60, 30, |x, y| {
                let pixel = Rect {
                    x,
                    y,
                    width: 1,
                    height: 1,
                };
                let place = Rect {
                    x: chat.x + 2,
                    y: chat.y + 2,
                    width: 7,
                    height: 7,
                };
                match (pixel.within(&chat), pixel.within(&place)) {
                    (true, true) => [dot; 4],
                    (true, false) => [90; 4],
                    _ => [page; 4],
                }
            })
        };
        let at = chat(10, 20);
        let first = shot(at, 1, 0);
        let before = first.captured;
        let settling = || Settling {
            started: before,
            since: before,
            ignored: vec![at],
            changes: Vec::new(),
        };
        // The dot pulses: noted, but no reason to wait, nor to ask where the chat is.
        let mut s = settling();
        let mut asked = 0;
        let pulsed = shot(at, 2, 0);
        assert!(s.took(&pulsed, &first, &mut || {
            asked += 1;
            vec![at]
        }));
        assert_eq!((s.since, s.changes.len(), asked), (before, 1, 0));
        assert!(!s.uncovered(&mut || vec![at], Instant::now()));
        assert_eq!(s.since, before);
        // Without the chat being ignored it is waited for.
        let mut s = Settling {
            ignored: Vec::new(),
            ..settling()
        };
        s.took(&pulsed, &first, &mut Vec::new);
        assert_eq!(s.since, pulsed.captured);
        // The page changes while the dot pulses.
        let mut s = settling();
        let page = shot(at, 2, 5);
        s.took(&page, &first, &mut || vec![at]);
        assert_eq!(s.since, page.captured);
        // The chat moves: what it leaves changes, though its new place is ignored now.
        let mut s = settling();
        let (to, moved) = (chat(30, 20), shot(chat(30, 20), 1, 0));
        s.took(&moved, &first, &mut || vec![to]);
        assert_eq!((s.since, &s.ignored), (moved.captured, &vec![to]));
        // It gets smaller, or closes: that is all inside where it was.
        for now in [vec![chat(10, 9)], vec![]] {
            let mut s = settling();
            let smaller = shot(chat(10, 9), 1, 0);
            s.took(&smaller, &first, &mut || now.clone());
            assert_eq!(s.since, before);
            let seen = Instant::now();
            assert!(s.uncovered(&mut || now.clone(), seen));
            assert_eq!(s.since, seen);
            assert!(!s.uncovered(&mut || now.clone(), Instant::now()), "once");
        }
        // It grows, or another comes up: nothing shows that didn't.
        let mut s = settling();
        assert!(!s.uncovered(&mut || vec![chat(5, 30), chat(50, 5)], Instant::now()));
        assert_eq!(s.since, before);
    }

    #[test]
    fn converts_bgrx_to_rgb() {
        let f = frame(2, 1, |x, _| {
            if x == 0 {
                [1, 2, 3, 0]
            } else {
                [4, 5, 6, 0xff]
            }
        });
        assert_eq!(f.rgb(), [3, 2, 1, 6, 5, 4]);
    }

    #[test]
    fn scales_down_by_averaging() {
        // 4×2 frame: left half black, right half white (B, G, R, X).
        let f = frame(4, 2, |x, _| {
            if x < 2 {
                [0, 0, 0, 0]
            } else {
                [255, 255, 255, 0]
            }
        });
        let (w, h, rgb) = f.rgb_scaled(2, 2);
        assert_eq!((w, h), (2, 1));
        assert_eq!(rgb, [0, 0, 0, 255, 255, 255]);
        // Red and blue come out in the right places.
        let f = frame(2, 2, |_, _| [10, 20, 30, 0]);
        assert_eq!(f.rgb_scaled(1, 1).2, [30, 20, 10]);
        // A frame that fits stays as it is.
        assert_eq!(f.rgb_scaled(100, 100).0, 2);
    }

    #[test]
    fn finds_the_changed_rectangle() {
        let a = frame(10, 8, |_, _| [0, 0, 0, 0]);
        assert_eq!(a.changed_since(&a.clone()), None);
        let b = frame(10, 8, |x, y| {
            if (3..=5).contains(&x) && (2..=6).contains(&y) {
                [9, 9, 9, 0]
            } else {
                [0, 0, 0, 0]
            }
        });
        assert_eq!(
            b.changed_since(&a),
            Some(Rect {
                x: 3,
                y: 2,
                width: 3,
                height: 5
            })
        );
        // The unused fourth byte doesn't count.
        let c = frame(10, 8, |_, _| [0, 0, 0, 0xff]);
        assert_eq!(c.changed_since(&a), None);
    }

    #[test]
    fn changes_in_ignored_areas_far_apart_dont_count() {
        let a = frame(20, 10, |_, _| [0, 0, 0, 0]);
        // A pulsing dot in the top left corner and another in the bottom right, as the bar's
        // workspace ring and the progress sheet do together.
        let dots = |x: u32, y: u32| (x < 2 && y < 2) || (x >= 18 && y >= 8);
        let b = frame(20, 10, |x, y| {
            if dots(x, y) {
                [9, 9, 9, 0]
            } else {
                [0, 0, 0, 0]
            }
        });
        let bar = Rect {
            x: 0,
            y: 0,
            width: 20,
            height: 2,
        };
        let sheet = Rect {
            x: 16,
            y: 7,
            width: 4,
            height: 3,
        };
        let both = b.changed_since(&a).unwrap();
        assert!(!both.within(&bar) && !both.within(&sheet));
        assert_eq!(b.changed_outside(&a, &[bar, sheet]), None);
        // With a change between them too, that change is what counts.
        let c = frame(20, 10, |x, y| {
            if dots(x, y) || (x == 9 && y == 5) {
                [9, 9, 9, 0]
            } else {
                [0, 0, 0, 0]
            }
        });
        assert_eq!(
            c.changed_outside(&a, &[bar, sheet]),
            Some(Rect {
                x: 9,
                y: 5,
                width: 1,
                height: 1
            })
        );
    }
}
