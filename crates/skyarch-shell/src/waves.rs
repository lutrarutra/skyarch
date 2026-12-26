//! The waves that move with the person's voice, or skyarch's: a ribbon of four see-through layers in shades of the
//! theme's accent. They follow how loud it is, which is all that the daemon tells of the sound
//! ([`heard`]), and are drawn at the screen's rate, only while they show. With less motion they stand still.

use std::cell::Cell;
use std::f64::consts::PI;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{cairo, glib};

const WIDTH: i32 = 240;
const HEIGHT: i32 = 34;
/// How fast each layer runs, how tight it is, and how much of it is seen.
const LAYERS: [(f64, f64, f64); 4] = [
    (3.5, 0.032, 0.55),
    (-5.0, 0.045, 0.5),
    (6.5, 0.058, 0.45),
    (-8.0, 0.074, 0.42),
];
/// How much black (below 0) or white is in the accent for each.
const ON_DARK: [f64; 4] = [-0.35, -0.12, 0.0, 0.22];
const ON_LIGHT: [f64; 4] = [0.35, -0.25, 0.0, 0.2];
/// What the daemon's meter says of a quiet room at most, and of a clear voice near the microphone (-42 and -18 dB).
const QUIET: f64 = 0.3;
const CLEAR: f64 = 0.7;
/// How high they are when nobody speaks, so that they are seen to listen.
const FLAT: f64 = 0.03;
/// How much of the way to a new loudness they go in a sixtieth of a second.
const FOLLOWS: f64 = 0.18;
/// A loudness that is older than this is of something that is over.
const STALE: Duration = Duration::from_millis(400);
/// The moment that is drawn when they stand still.
const STILL: (f64, f64) = (1.2, 0.5);

/// The latest loudness, and when it came: told on another thread, many times a second.
static LOUDNESS: Mutex<Option<(f64, Instant)>> = Mutex::new(None);

/// How loud it is now, from 0 to 1 as the daemon's meter has it.
pub fn heard(level: f64) {
    if let Ok(mut latest) = LOUDNESS.lock() {
        *latest = Some((level, Instant::now()));
    }
}

/// How high the waves are for the latest loudness.
fn height_now() -> f64 {
    let latest = LOUDNESS.lock().ok().and_then(|latest| *latest);
    match latest {
        Some((level, at)) if at.elapsed() < STALE => height(level),
        _ => FLAT,
    }
}

fn height(level: f64) -> f64 {
    let voice = ((level - QUIET) / (CLEAR - QUIET)).clamp(0.0, 1.0);
    FLAT + (1.0 - FLAT) * voice
}

/// `now` after `passed` seconds on the way to `to`.
fn nearer(now: f64, to: f64, passed: f64) -> f64 {
    now + (to - now) * (1.0 - (1.0 - FOLLOWS).powf(passed * 60.0))
}

/// The upper edge of a layer over the middle at `x`, `time` seconds in.
fn wave(x: f64, time: f64, height: f64, (speed, tight, _): (f64, f64, f64)) -> f64 {
    let ends = (PI * x / f64::from(WIDTH)).sin().max(0.0).powf(1.3);
    let most = f64::from(HEIGHT) / 2.0 - 2.0;
    (x * tight + time * speed).sin() * (x * 0.021 - time * 1.3).sin() * ends * height * most
}

/// `colour` with some black or white in it.
fn shade(colour: [f64; 3], mix: f64) -> [f64; 3] {
    let to = if mix < 0.0 { 0.0 } else { 1.0 };
    colour.map(|c| c + (to - c) * mix.abs())
}

/// The waves. `muted`: grey, and flat, as nothing can be heard.
pub fn waves(muted: bool) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(WIDTH);
    area.set_content_height(HEIGHT);
    area.set_valign(gtk::Align::Center);
    area.add_css_class("waves");
    area.set_accessible_role(gtk::AccessibleRole::Presentation);
    let shown = Rc::new(Cell::new((0.0, if muted { 0.0 } else { FLAT })));
    if muted {
        area.add_css_class("muted");
    } else if skyarch_ui::moves(&area) {
        let shown = shown.clone();
        let before = Cell::new(None);
        // It runs only while the area is on the screen.
        area.add_tick_callback(move |area, clock| {
            let now = clock.frame_time();
            let passed = before.replace(Some(now)).map_or(0, |before| now - before);
            let passed = passed as f64 / 1e6;
            let (time, height) = shown.get();
            shown.set((time + passed, nearer(height, height_now(), passed)));
            area.queue_draw();
            glib::ControlFlow::Continue
        });
    } else {
        shown.set(STILL);
    }
    area.set_draw_func(move |area, cairo, _, _| {
        let colour = area.color();
        let colour = [colour.red(), colour.green(), colour.blue()].map(f64::from);
        let shades = match (muted, skyarch_settings::logo::looks_dark()) {
            (true, _) => [0.0; 4],
            (_, true) => ON_DARK,
            (_, false) => ON_LIGHT,
        };
        // It can't be drawn: then there is the text.
        let _ = draw(cairo, shown.get(), shades.map(|mix| shade(colour, mix)));
    });
    area
}

fn draw(
    cairo: &cairo::Context,
    (time, height): (f64, f64),
    shades: [[f64; 3]; 4],
) -> Result<(), cairo::Error> {
    let middle = f64::from(HEIGHT) / 2.0;
    for (layer, [red, green, blue]) in LAYERS.into_iter().zip(shades) {
        cairo.set_source_rgba(red, green, blue, layer.2);
        let steps = || (0..=WIDTH / 2).map(|step| f64::from(2 * step));
        // A line, at the least, where nothing moves.
        for x in steps() {
            cairo.line_to(x, middle + wave(x, time, height, layer) - 1.0);
        }
        for x in steps().rev() {
            cairo.line_to(x, middle - wave(x, time, height, layer) + 1.0);
        }
        cairo.fill()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_as_high_as_it_is_loud() {
        assert_eq!(height(0.0), FLAT);
        assert_eq!(height(QUIET), FLAT);
        assert!((height(0.5) - 0.5).abs() < 0.05);
        assert!((height(CLEAR) - 1.0).abs() < 1e-9 && (height(1.0) - 1.0).abs() < 1e-9);
        // They stay inside, and end at the edges.
        for layer in LAYERS {
            for step in 0..500 {
                let (x, time) = (f64::from(step % 241), f64::from(step) * 0.07);
                assert!(wave(x, time, 1.0, layer).abs() <= f64::from(HEIGHT) / 2.0 - 1.0);
            }
            assert!(wave(0.0, 3.0, 1.0, layer).abs() < 1e-9);
        }
    }

    #[test]
    fn they_follow_as_fast_on_every_screen() {
        let after =
            |rate: u32| (0..rate / 10).fold(0.0, |now, _| nearer(now, 1.0, 1.0 / f64::from(rate)));
        assert!((after(60) - after(120)).abs() < 1e-9);
        // Most of the way in a tenth of a second.
        assert!(after(60) > 0.65);
    }

    #[test]
    fn what_is_long_over_is_silence() {
        *LOUDNESS.lock().unwrap() = Instant::now().checked_sub(STALE).map(|at| (0.9, at));
        assert_eq!(height_now(), FLAT);
        heard(0.9);
        assert!(height_now() > 0.9);
    }

    #[test]
    fn the_shades_are_of_the_accent() {
        assert_eq!(shade([0.2, 0.4, 1.0], 0.0), [0.2, 0.4, 1.0]);
        assert_eq!(shade([0.2, 0.4, 1.0], -0.5), [0.1, 0.2, 0.5]);
        assert_eq!(shade([0.0, 0.5, 1.0], 0.5), [0.5, 0.75, 1.0]);
    }
}
