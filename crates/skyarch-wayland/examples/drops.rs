//! Drags windows about in a nested Hyprland with a virtual pointer, and compares the box that shows where one would go
//! with where it went, to the pixel. `dev/drops/run.sh` starts the desktop it needs:
//!
//! ```text
//! drops check [SEED [DROPS]]       drops at chance, at the edges, then the cases with a rule of their own
//! drops picture OUTPUT FILE X Y [AFTER]    a drag held at a place, as a picture (PPM), and what came of it
//! drops film OUTPUT FOLDER X,Y…    the pictures of one drag through these places
//! ```
//!
//! Every window there is grey, so what is blue on the screen is the box.

use std::error::Error;
use std::fs::File;
use std::io::Write as _;
use std::os::fd::AsFd as _;
use std::path::Path;
use std::process::ExitCode;
use std::thread::sleep;
use std::time::{Duration, Instant};

use rustix::fs::{MemfdFlags, memfd_create};
use skyarch_hypr::{Instance, Monitor, Window};
use skyarch_wayland::{Frame, Layout, Session};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_pointer::ButtonState;
use wayland_client::protocol::{wl_registry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const LEFT: u32 = 0x110;
const ESCAPE: u32 = 1;
const SUPER: u32 = 64;
const KEYMAP: &str = r#"xkb_keymap {
  xkb_keycodes { include "evdev" };
  xkb_types { include "complete" };
  xkb_compat { include "complete" };
  xkb_symbols { include "pc+us" };
};"#;

#[derive(Debug)]
struct Ignored;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Ignored {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Ignored: ignore WlSeat);
delegate_noop!(Ignored: ZwpVirtualKeyboardManagerV1);
delegate_noop!(Ignored: ZwpVirtualKeyboardV1);
delegate_noop!(Ignored: ZwlrVirtualPointerManagerV1);
delegate_noop!(Ignored: ZwlrVirtualPointerV1);

/// A hand on the mouse and one on Super.
struct Hands {
    queue: EventQueue<Ignored>,
    keyboard: ZwpVirtualKeyboardV1,
    pointer: ZwlrVirtualPointerV1,
    started: Instant,
    /// All monitors: left, top, width, height.
    all: [f64; 4],
    at: (f64, f64),
}

impl Hands {
    fn new(monitors: &[Monitor]) -> Result<Hands> {
        let connection = Connection::connect_to_env()?;
        let (globals, queue) = registry_queue_init::<Ignored>(&connection)?;
        let handle = queue.handle();
        let seat: WlSeat = globals.bind(&handle, 1..=7, ())?;
        let keyboards: ZwpVirtualKeyboardManagerV1 = globals.bind(&handle, 1..=1, ())?;
        let pointers: ZwlrVirtualPointerManagerV1 = globals.bind(&handle, 1..=2, ())?;
        let keyboard = keyboards.create_virtual_keyboard(&seat, &handle, ());
        let mut file = File::from(memfd_create("keymap", MemfdFlags::CLOEXEC)?);
        file.write_all(KEYMAP.as_bytes())?;
        file.write_all(&[0])?;
        keyboard.keymap(1, file.as_fd(), KEYMAP.len() as u32 + 1);
        let mut hands = Hands {
            pointer: pointers.create_virtual_pointer(Some(&seat), &handle, ()),
            keyboard,
            queue,
            started: Instant::now(),
            all: bounds(monitors),
            at: (0.0, 0.0),
        };
        hands.done()?;
        Ok(hands)
    }

    fn done(&mut self) -> Result<()> {
        self.queue.roundtrip(&mut Ignored)?;
        Ok(())
    }

    fn time(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }

    fn hold(&mut self, modifiers: u32) -> Result<()> {
        self.keyboard.modifiers(modifiers, 0, 0, 0);
        self.done()
    }

    fn key(&mut self, code: u32) -> Result<()> {
        self.keyboard.key(self.time(), code, 1);
        self.keyboard.key(self.time(), code, 0);
        self.done()
    }

    fn button(&mut self, state: ButtonState) -> Result<()> {
        self.pointer.button(self.time(), LEFT, state);
        self.pointer.frame();
        self.done()
    }

    fn go(&mut self, x: f64, y: f64) -> Result<()> {
        // Finer than a pixel of the layout.
        const FINE: f64 = 8.0;
        let [left, top, width, height] = self.all;
        let part = |at: f64| (at * FINE).round() as u32;
        self.pointer.motion_absolute(
            self.time(),
            part(x - left),
            part(y - top),
            part(width),
            part(height),
        );
        self.pointer.frame();
        self.at = (x, y);
        self.done()
    }

    /// There in `steps`, one each `pause`.
    fn slide(&mut self, to: (f64, f64), steps: u32, pause: Duration) -> Result<()> {
        let from = self.at;
        for step in 1..=steps {
            let part = f64::from(step) / f64::from(steps);
            self.go(
                from.0 + (to.0 - from.0) * part,
                from.1 + (to.1 - from.1) * part,
            )?;
            sleep(pause);
        }
        Ok(())
    }

    /// Takes hold of a window at `from`, and brings it to `to` without letting go.
    fn take(&mut self, from: (f64, f64), to: (f64, f64)) -> Result<()> {
        self.go(from.0, from.1)?;
        self.hold(SUPER)?;
        self.button(ButtonState::Pressed)?;
        // Far enough for a drag, also where it ends at the start.
        let past = if to.0 > from.0 { 40.0 } else { -40.0 };
        self.slide((from.0 + past, from.1), 3, Duration::from_millis(4))?;
        self.slide(to, 6, Duration::from_millis(4))
    }

    fn drop(&mut self) -> Result<()> {
        self.button(ButtonState::Released)?;
        self.hold(0)?;
        settle();
        Ok(())
    }
}

fn settle() {
    sleep(Duration::from_millis(60));
}

fn bounds(monitors: &[Monitor]) -> [f64; 4] {
    let mut all = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for monitor in monitors {
        let [left, top, width, height] = place(monitor);
        all[0] = all[0].min(left);
        all[1] = all[1].min(top);
        all[2] = all[2].max(left + width);
        all[3] = all[3].max(top + height);
    }
    [all[0], all[1], all[2] - all[0], all[3] - all[1]]
}

fn place(monitor: &Monitor) -> [f64; 4] {
    [
        f64::from(monitor.x),
        f64::from(monitor.y),
        (f64::from(monitor.width) / monitor.scale).round(),
        (f64::from(monitor.height) / monitor.scale).round(),
    ]
}

/// The first and the last column and row with something blue.
fn blue(frame: &Frame) -> Option<[i32; 4]> {
    let mut found: Option<[i32; 4]> = None;
    let width = frame.width as usize;
    for (i, pixel) in frame.rgb().as_chunks::<3>().0.iter().enumerate() {
        if i32::from(pixel[2]) - i32::from(pixel[0]) > 15 {
            let (x, y) = ((i % width) as i32, (i / width) as i32);
            let [left, top, right, bottom] = found.unwrap_or([x, y, x, y]);
            found = Some([left.min(x), top.min(y), right.max(x), bottom.max(y)]);
        }
    }
    found
}

struct Desk {
    hyprland: Instance,
    screen: Session,
    hands: Hands,
    monitors: Vec<Monitor>,
    chance: u64,
    compared: u32,
    wrong: u32,
    worst: i32,
}

impl Desk {
    fn new(seed: u64) -> Result<Desk> {
        let hyprland = Instance::find()?;
        let monitors = hyprland.monitors()?;
        Ok(Desk {
            screen: Session::connect(None, Layout::from_keys([]))?,
            hands: Hands::new(&monitors)?,
            monitors,
            hyprland,
            chance: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            compared: 0,
            wrong: 0,
            worst: 0,
        })
    }

    /// From 0 to 1, by the seed.
    fn chance(&mut self) -> f64 {
        self.chance ^= self.chance << 13;
        self.chance ^= self.chance >> 7;
        self.chance ^= self.chance << 17;
        (self.chance >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn within(&mut self, [left, top, width, height]: [f64; 4]) -> (f64, f64) {
        (left + self.chance() * width, top + self.chance() * height)
    }

    fn run(&self, expression: &str) -> Result<()> {
        self.hyprland.dispatch(expression)?;
        settle();
        Ok(())
    }

    fn windows(&self) -> Result<Vec<Window>> {
        let mut windows = self.hyprland.windows()?;
        windows.retain(|w| w.mapped && !w.hidden);
        windows.sort_by(|a, b| a.title.cmp(&b.title));
        Ok(windows)
    }

    fn window(&self, title: &str) -> Result<Window> {
        let mut all = self.hyprland.windows()?.into_iter();
        Ok(all.find(|w| w.title == title).ok_or("the window is gone")?)
    }

    /// One more window, `title`.
    fn open(&self, title: &str) -> Result<()> {
        self.hyprland.dispatch(&format!(
            "hl.dsp.exec_cmd(\"kitty -1 --title {title} -o background=#505050 -o cursor=#505050 \
             -o confirm_os_window_close=0 sleep inf\")"
        ))?;
        let until = Instant::now() + Duration::from_secs(40);
        while !self.windows()?.iter().any(|w| w.title == title) {
            if Instant::now() > until {
                return Err(format!("{title} didn't open").into());
            }
            settle();
        }
        sleep(Duration::from_millis(300));
        Ok(())
    }

    fn frame(&mut self, output: &str) -> Result<Frame> {
        let mut capture = self.screen.capture(output, false)?;
        let until = Instant::now() + Duration::from_secs(3);
        let frame = self.screen.next_frame(&mut capture, Some(until))?;
        Ok(frame.ok_or("no picture of the screen")?)
    }

    /// Where the box is: the monitor, and its pixels.
    fn shown(&mut self) -> Result<Vec<(usize, [i32; 4])>> {
        sleep(Duration::from_millis(40));
        let mut shown = Vec::new();
        for (i, name) in names(&self.monitors).into_iter().enumerate() {
            if let Some(found) = blue(&self.frame(&name)?) {
                shown.push((i, found));
            }
        }
        Ok(shown)
    }

    /// The pixels of a window, as Hyprland rounds them.
    fn pixels(&self, window: &Window) -> Result<(usize, [i32; 4])> {
        let on = |m: &Monitor| m.id == window.monitor;
        let i = self.monitors.iter().position(on).ok_or("no monitor")?;
        let monitor = &self.monitors[i];
        let edge = |at: i32, of: i32| (f64::from(at - of) * monitor.scale).round() as i32;
        let ([x, y], [w, h]) = (window.at, window.size);
        let (left, top) = (monitor.x, monitor.y);
        let to = [edge(x + w, left) - 1, edge(y + h, top) - 1];
        Ok((i, [edge(x, left), edge(y, top), to[0], to[1]]))
    }

    fn fault(&mut self, what: &str) {
        self.wrong += 1;
        println!("WRONG {what}");
    }

    /// Drags `title` from a part of it to `to`, and compares.
    fn compare(&mut self, what: &str, title: &str, part: (f64, f64), to: (f64, f64)) -> Result<()> {
        let window = self.window(title)?;
        let from = (
            f64::from(window.at[0]) + f64::from(window.size[0]) * part.0,
            f64::from(window.at[1]) + f64::from(window.size[1]) * part.1,
        );
        self.hands.take(from, to)?;
        let shown = self.shown()?;
        self.hands.drop()?;
        let left = self.shown()?;
        let went = self.pixels(&self.window(title)?)?;
        self.compared += 1;
        if !left.is_empty() {
            self.fault(&format!("{what}: still there after the drop, {left:?}"));
        }
        match shown[..] {
            [(on, place)] if on == went.0 => {
                let off = place.iter().zip(went.1).map(|(a, b)| (a - b).abs());
                let off = off.max().unwrap_or(0);
                self.worst = self.worst.max(off);
                if off > 0 {
                    self.fault(&format!(
                        "{what}: {off} pixels off, {place:?} and not {:?}",
                        went.1
                    ));
                }
            }
            _ => self.fault(&format!("{what}: shown {shown:?}, went to {went:?}")),
        }
        Ok(())
    }

    /// While a window is held somewhere nothing may show.
    fn nothing(&mut self, what: &str) -> Result<()> {
        let shown = self.shown()?;
        self.compared += 1;
        if !shown.is_empty() {
            self.fault(&format!("{what}: shown {shown:?}"));
        }
        Ok(())
    }

    fn at_chance(&mut self, drops: u32) -> Result<()> {
        let most = 7;
        for number in 0..drops {
            let count = self.windows()?.len();
            if number % (drops / most).max(1) == 0 && count < most as usize {
                self.open(&format!("w{count}"))?;
            }
            let windows = self.windows()?;
            // The tiles are of other sizes too.
            let one = &windows[(self.chance() * windows.len() as f64) as usize];
            let (address, title) = (one.address, one.title.clone());
            if self.chance() < 0.5 {
                let ratio = 0.5 + self.chance();
                self.run(&format!(
                    "hl.dsp.focus({{ window = \"address:{address}\" }})"
                ))?;
                // One alone has no ratio.
                let _ = self.run(&format!("hl.dsp.layout(\"splitratio {ratio:.3} exact\")"));
            }
            let part = (0.05 + self.chance() * 0.9, 0.05 + self.chance() * 0.9);
            // Anywhere on a screen: also over gaps, and where bars are.
            let on = (self.chance() * self.monitors.len() as f64) as usize;
            let to = self.within(place(&self.monitors[on]).map(|v| v - 0.1));
            let what = format!("drop {number} of {} windows to {to:.1?}", windows.len());
            self.compare(&what, &title, part, to)?;
        }
        Ok(())
    }

    /// The tiles on a monitor, by their titles: left, top, right, bottom.
    fn tiles(&self, on: usize) -> Result<Vec<(String, [f64; 4])>> {
        let mut windows = self.windows()?;
        windows.retain(|w| w.monitor == self.monitors[on].id && !w.floating);
        let edges = |w: Window| {
            let [x, y, w_, h] = [w.at[0], w.at[1], w.size[0], w.size[1]].map(f64::from);
            (w.title, [x, y, x + w_, y + h])
        };
        Ok(windows.into_iter().map(edges).collect())
    }

    /// At each edge of what the tiles take the window gets that whole side, and the others keep their arrangement in the
    /// rest. Further in it goes beside the tile there.
    fn edges(&mut self, on: usize, what: &str) -> Result<()> {
        let count = self.tiles(on)?.len();
        for (side, name) in ["left", "right", "top", "bottom"].into_iter().enumerate() {
            // Near a corner, at a third and near the other; from the screen's edge to well within the zone.
            for (along, depth) in [(0.12, 2.0), (0.34, 12.0), (0.88, -8.0)] {
                let tiles = self.tiles(on)?;
                let all = around(&tiles);
                let pick = (self.chance() * tiles.len() as f64) as usize;
                let title = tiles[pick].0.clone();
                let (x, y) = (
                    all[0] + (all[2] - all[0]) * along,
                    all[1] + (all[3] - all[1]) * along,
                );
                let to = match side {
                    0 => (all[0] + depth, y),
                    1 => (all[2] - depth, y),
                    2 => (x, all[1] + depth),
                    _ => (x, all[3] - depth),
                };
                let what = format!("{what}, {count} windows, {title} {name} at {along} {depth}");
                // The others alone, as they are while it is held.
                let window = self.window(&title)?;
                let from = self.middle(&title)?;
                self.hands.take(from, to)?;
                let mut before = self.tiles(on)?;
                before.retain(|t| t.0 != title);
                self.hands.drop()?;
                let from = self.window(&title)?;
                if from.address != window.address {
                    return Err("another window".into());
                }
                // Once more from there, with the box.
                self.compare(&what, &title, (0.5, 0.4), to)?;
                let mut after = self.tiles(on)?;
                let at = after.iter().position(|t| t.0 == title).ok_or("gone")?;
                let mine = after.remove(at).1;
                let half = |low: usize| (all[low + 2] - all[low]) / 2.0;
                let mut whole = all;
                match side {
                    0 => whole[2] = all[0] + half(0),
                    1 => whole[0] = all[2] - half(0),
                    2 => whole[3] = all[1] + half(1),
                    _ => whole[1] = all[3] - half(1),
                }
                // Half, but for the gap between the two.
                if mine.iter().zip(whole).any(|(a, b)| (a - b).abs() > 8.0) {
                    self.fault(&format!("{what}: took {mine:?} and not {whole:?}"));
                }
                if !alike(&before, &after) {
                    self.fault(&format!(
                        "{what}: the others were {before:?}, are {after:?}"
                    ));
                }
            }
        }
        Ok(())
    }

    fn at_the_edges(&mut self) -> Result<()> {
        self.close_all()?;
        let first = place(&self.monitors[0]);
        let inside = (first[0] + 200.0, first[1] + 200.0);
        self.hands.go(inside.0, inside.1)?;
        settle();
        self.open("w0")?;
        for count in 2..=5 {
            self.open(&format!("w{}", count - 1))?;
            // Of other sizes than halves.
            let _ = self.run("hl.dsp.layout(\"splitratio 1.3 exact\")");
            self.edges(0, "the first screen")?;
        }
        // As many as before beside each other and above each other, further in: never a whole side.
        for (across, down) in [(0.3, 0.3), (0.7, 0.3), (0.3, 0.7), (0.7, 0.7)] {
            let tiles = self.tiles(0)?;
            let all = around(&tiles);
            let to = (
                all[0] + (all[2] - all[0]) * across,
                all[1] + (all[3] - all[1]) * down,
            );
            let title = tiles[0].0.clone();
            self.compare(&format!("further in {to:?}"), &title, (0.5, 0.4), to)?;
            let mine = self.window(&title)?.size.map(f64::from);
            // Half of a tile that is as wide as all of them is that wide too, but not half of all.
            let part = [mine[0] / (all[2] - all[0]), mine[1] / (all[3] - all[1])];
            if part[0].max(part[1]) > 0.9 && part[0].min(part[1]) > 0.45 {
                self.fault(&format!("further in {to:?}: took a whole side, {mine:?}"));
            }
        }

        // All to the other screen, each at an edge, and on.
        let second = place(&self.monitors[1]);
        for i in 0..4 {
            let to = (second[0] + second[2] - 1.0, second[1] + second[3] * 0.3);
            self.compare("over to the other's edge", &format!("w{i}"), (0.5, 0.4), to)?;
        }
        self.edges(1, "the second screen")?;

        // A workspace that lies over the others.
        self.close_all()?;
        self.hands.go(inside.0, inside.1)?;
        self.run("hl.dsp.workspace.toggle_special(\"magic\")")?;
        for i in 0..3 {
            self.open(&format!("w{i}"))?;
        }
        self.edges(0, "the special workspace")?;
        self.close_all()?;

        // At the edge a window over the tiles is no matter, and one that floats itself takes nothing.
        for i in 0..4 {
            self.open(&format!("w{i}"))?;
        }
        self.run("hl.dsp.window.float({ window = \"title:w3\", action = \"toggle\" })")?;
        self.run("hl.dsp.window.resize({ window = \"title:w3\", x = 200, y = 150 })")?;
        self.edges_with_a_floating_one()
    }

    fn edges_with_a_floating_one(&mut self) -> Result<()> {
        let all = around(&self.tiles(0)?);
        let to = (all[2] - 3.0, all[1] + (all[3] - all[1]) * 0.3);
        let w3 = self.middle("w3")?;
        self.hands.take(w3, to)?;
        self.nothing("a floating one at the edge")?;
        self.hands.drop()?;
        self.compare("under a floating one", "w0", (0.2, 0.2), to)?;
        let mine = self.window("w0")?.size.map(f64::from);
        if mine[1] < (all[3] - all[1]) - 2.0 {
            self.fault(&format!("under a floating one: took {mine:?}"));
        }
        Ok(())
    }

    fn close_all(&mut self) -> Result<()> {
        for window in self.windows()? {
            self.run(&format!(
                "hl.dsp.window.close({{ window = \"address:{}\" }})",
                window.address
            ))?;
        }
        sleep(Duration::from_millis(500));
        Ok(())
    }

    fn middle(&self, title: &str) -> Result<(f64, f64)> {
        let window = self.window(title)?;
        Ok((
            f64::from(window.at[0]) + f64::from(window.size[0]) * 0.5 + 0.3,
            f64::from(window.at[1]) + f64::from(window.size[1]) * 0.4,
        ))
    }

    fn special(&mut self) -> Result<()> {
        self.close_all()?;
        let focus = |title: &str| format!("hl.dsp.focus({{ window = \"title:{title}\" }})");
        let first = place(&self.monitors[0]);
        let second = place(&self.monitors[1]);
        self.hands.go(first[0] + 200.0, first[1] + 200.0)?;
        settle();

        self.open("a")?;
        let to = (first[0] + 300.0, first[1] + 300.0);
        self.compare("one alone", "a", (0.5, 0.5), to)?;
        let to = (second[0] + 300.0, second[1] + 300.0);
        self.compare("to an empty monitor", "a", (0.9, 0.9), to)?;
        let to = (first[0] + 300.0, first[1] + 300.0);
        self.compare("and back", "a", (0.1, 0.1), to)?;

        self.open("b")?;
        self.open("c")?;
        let old = self.middle("b")?;
        self.compare("over its own old place", "b", (0.5, 0.4), old)?;
        // A pixel on each side of the lines where another half is meant.
        let c = self.window("c")?;
        let [x, y, w, h] = [c.at[0], c.at[1], c.size[0], c.size[1]].map(f64::from);
        for (i, (dx, dy)) in [
            (0.49, 0.5),
            (0.51, 0.5),
            (0.5, 0.49),
            (0.5, 0.51),
            (0.01, 0.02),
        ]
        .into_iter()
        .enumerate()
        {
            let to = (x + w * dx, y + h * dy);
            self.compare(&format!("near a line, {i}"), "a", (0.3, 0.3), to)?;
        }

        // A group takes it in, also at its bar, and goes as a whole.
        self.run(&focus("b"))?;
        self.run("hl.dsp.group.toggle()")?;
        let to = self.middle("b")?;
        self.compare("into a group", "a", (0.5, 0.5), to)?;
        self.run(&focus("a"))?;
        let to = self.middle("c")?;
        self.compare("a group", "a", (0.5, 0.5), (to.0 - 60.0, to.1))?;
        let a = self.window("a")?;
        let bar = (f64::from(a.at[0]) + 40.0, f64::from(a.at[1]) - 8.0);
        self.compare("onto a group's bar", "c", (0.5, 0.5), bar)?;
        self.run(&focus("c"))?;
        self.run("hl.dsp.window.move({ out_of_group = true })")?;
        self.run(&focus("a"))?;
        self.run("hl.dsp.group.toggle()")?;

        // Over a floating one it still goes to the tile below.
        self.open("f")?;
        self.run("hl.dsp.window.float({ window = \"title:f\", action = \"toggle\" })")?;
        self.run("hl.dsp.window.resize({ window = \"title:f\", x = 200, y = 150 })")?;
        self.run("hl.dsp.window.move({ window = \"title:f\", x = 100, y = 100 })")?;
        self.compare("over a floating one", "c", (0.5, 0.5), (200.0, 170.0))?;
        // One that floats lands where it is dropped.
        let f = self.middle("f")?;
        self.hands.take(f, (f.0 + 200.0, f.1 + 100.0))?;
        self.nothing("a floating one")?;
        self.hands.drop()?;
        self.run("hl.dsp.window.pin()")?;
        let f = self.middle("f")?;
        self.hands.take(f, (f.0 - 100.0, f.1))?;
        self.nothing("a pinned one")?;
        self.hands.drop()?;
        self.run("hl.dsp.window.close({ window = \"title:f\" })")?;
        sleep(Duration::from_millis(300));

        // What ends a drag otherwise.
        let (c, a) = (self.middle("c")?, self.middle("a")?);
        self.hands.take(c, a)?;
        let held = self.shown()?;
        self.hands.key(ESCAPE)?;
        self.nothing("after Escape")?;
        let went = self.pixels(&self.window("c")?)?;
        if held != [went] {
            self.fault(&format!("Escape: shown {held:?}, went to {went:?}"));
        }
        self.hands.drop()?;

        let (c, a) = (self.middle("c")?, self.middle("a")?);
        self.hands.take(c, a)?;
        self.run("hl.dsp.focus({ workspace = \"9\" })")?;
        self.nothing("after another workspace came")?;
        self.hands
            .slide((a.0 + 30.0, a.1), 3, Duration::from_millis(4))?;
        let there = self.shown()?;
        self.hands.drop()?;
        let went = self.pixels(&self.window("c")?)?;
        if there != [went] {
            self.fault(&format!(
                "on the other workspace: shown {there:?}, went to {went:?}"
            ));
        }

        // The tiles change while the pointer stands.
        self.run("hl.dsp.focus({ window = \"title:a\" })")?;
        let (a, b) = (self.middle("a")?, self.middle("b")?);
        self.hands.take(a, b)?;
        let before = self.shown()?;
        self.run("hl.dsp.window.close({ window = \"title:b\" })")?;
        sleep(Duration::from_millis(300));
        let after = self.shown()?;
        self.hands.drop()?;
        let went = self.pixels(&self.window("a")?)?;
        if before == after || after != [went] {
            self.fault(&format!(
                "a tile closed: {before:?}, {after:?}, went to {went:?}"
            ));
        }

        // The dragged one closes.
        self.open("d")?;
        let (d, a) = (self.middle("d")?, self.middle("a")?);
        self.hands.take(d, a)?;
        self.run("hl.dsp.window.close({ window = \"title:d\" })")?;
        sleep(Duration::from_millis(300));
        self.nothing("after the dragged one closed")?;
        self.hands.drop()?;

        // Where a window fills the screen nothing can be tiled.
        self.open("e")?;
        let e = self.middle("e")?;
        self.compare(
            "the other monitor",
            "e",
            (0.5, 0.4),
            (second[0] + 200.0, 200.0),
        )?;
        let there = self.middle("e")?;
        self.run(&focus("e"))?;
        self.run("hl.dsp.window.fullscreen()")?;
        let a = self.middle("a")?;
        self.hands.take(a, there)?;
        self.nothing("over a full screen")?;
        self.hands.slide(e, 4, Duration::from_millis(4))?;
        self.hands.drop()?;
        Ok(())
    }
}

/// All that the tiles take.
fn around(tiles: &[(String, [f64; 4])]) -> [f64; 4] {
    let mut all = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for (_, tile) in tiles {
        all = [
            all[0].min(tile[0]),
            all[1].min(tile[1]),
            all[2].max(tile[2]),
            all[3].max(tile[3]),
        ];
    }
    all
}

/// Whether the tiles share their room as before, though it is another.
fn alike(before: &[(String, [f64; 4])], after: &[(String, [f64; 4])]) -> bool {
    let (from, to) = (around(before), around(after));
    // The gaps stay as wide as they are while all else shrinks.
    const GAPS: f64 = 16.0;
    before.len() == after.len()
        && before.iter().zip(after).all(|(a, b)| {
            a.0 == b.0
                && (0..4).all(|i| {
                    let axis = i % 2;
                    let (was, is) = (from[axis + 2] - from[axis], to[axis + 2] - to[axis]);
                    ((a.1[i] - from[axis]) / was * is - (b.1[i] - to[axis])).abs() <= GAPS
                })
        })
}

fn names(monitors: &[Monitor]) -> Vec<String> {
    monitors.iter().map(|m| m.name.clone()).collect()
}

fn save(frame: &Frame, file: &Path) -> Result<()> {
    let mut to = File::create(file)?;
    write!(to, "P6\n{} {}\n255\n", frame.width, frame.height)?;
    to.write_all(&frame.rgb())?;
    Ok(())
}

fn main() -> Result<ExitCode> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        ["check", ref more @ ..] => {
            let number = |i: usize, or: u64| more.get(i).map_or(Ok(or), |n| n.parse());
            let mut desk = Desk::new(number(0, 1)?)?;
            desk.at_chance(number(1, 140)? as u32)?;
            let (compared, wrong) = (desk.compared, desk.wrong);
            println!(
                "{compared} drops at chance, {wrong} wrong, at most {} pixels off",
                desk.worst
            );
            desk.at_the_edges()?;
            println!("{} with the edges, {} wrong", desk.compared, desk.wrong);
            desk.special()?;
            println!(
                "{} compared, {} wrong, at most {} pixels off",
                desk.compared, desk.wrong, desk.worst
            );
            Ok(if desk.wrong == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        // The window whose title is `drag` to a place in the layout, held there.
        ["picture", output, file, x, y, ref after @ ..] => {
            let mut desk = Desk::new(1)?;
            let from = desk.middle("drag")?;
            desk.hands.take(from, (x.parse()?, y.parse()?))?;
            sleep(Duration::from_millis(600));
            save(&desk.frame(output)?, Path::new(file))?;
            desk.hands.drop()?;
            if let [after] = after {
                sleep(Duration::from_millis(900));
                save(&desk.frame(output)?, Path::new(after))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        ["film", output, folder, ref places @ ..] => film(output, Path::new(folder), places),
        _ => Err(
            "check [SEED [DROPS]], picture OUTPUT FILE X Y [AFTER] or film OUTPUT FOLDER X,Y…"
                .into(),
        ),
    }
}

/// One drag by `places`, while another connection takes every frame. They are in pictures named by the milliseconds since
/// the start.
fn film(output: &str, folder: &Path, places: &[&str]) -> Result<ExitCode> {
    let place = |text: &&str| -> Result<(f64, f64)> {
        let (x, y) = text.split_once(',').ok_or("X,Y")?;
        Ok((x.parse()?, y.parse()?))
    };
    let places = places.iter().map(place).collect::<Result<Vec<_>>>()?;
    let mut desk = Desk::new(1)?;
    let from = desk.middle("drag")?;
    let mut hands = desk.hands;
    let dragging = std::thread::spawn(move || {
        let drag = || -> Result<()> {
            hands.go(from.0, from.1)?;
            sleep(Duration::from_millis(400));
            hands.hold(SUPER)?;
            hands.button(ButtonState::Pressed)?;
            for place in places {
                hands.slide(place, 60, Duration::from_millis(8))?;
                sleep(Duration::from_millis(350));
            }
            hands.drop()?;
            sleep(Duration::from_millis(700));
            Ok(())
        };

        drag().map_err(|e| e.to_string())
    });
    let mut capture = desk.screen.capture(output, true)?;
    let started = Instant::now();
    while !dragging.is_finished() {
        let until = Instant::now() + Duration::from_millis(100);
        if let Some(frame) = desk.screen.next_frame(&mut capture, Some(until))? {
            let at = started.elapsed().as_millis();
            save(&frame, &folder.join(format!("{at:06}.ppm")))?;
        }
    }
    dragging.join().map_err(|_| "the drag failed")??;
    Ok(ExitCode::SUCCESS)
}
