//! The mark of something that goes on: spokes, one of them bright, which goes round in steps.
//!
//! It costs next to nothing: each step is a small picture, ten in a second, and the next is only asked for
//! once the last was drawn. So nothing runs while it isn't seen: where it is hidden or on a workspace that
//! isn't shown, no frame is drawn, and scrolled out of view it only looks now and then whether it is back.
//! GTK's own spinner turns with every frame of the display instead.

use std::cell::Cell;
use std::f64::consts::TAU;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Align, glib, graphene};

/// Its size, in layout pixels: that of a step's icon.
const SIZE: i32 = 14;
const SPOKES: i64 = 8;
/// How long a step takes, in microseconds: so long a spoke is the bright one.
pub const STEP: i64 = 100_000;
/// How often one that is scrolled out of view looks whether it is back.
const AWAY: Duration = Duration::from_millis(500);
/// The dot in its place where nothing is to move.
const DOT: f64 = 4.0;

/// Turns for as long as it is seen, and is a still dot where the person wants less motion. Nothing to the
/// accessibility tree: say it in words, beside.
pub fn turning() -> gtk::DrawingArea {
    let area: gtk::DrawingArea = glib::Object::builder()
        .property("accessible-role", gtk::AccessibleRole::Presentation)
        .build();
    area.set_content_width(SIZE);
    area.set_content_height(SIZE);
    area.set_valign(Align::Center);
    area.add_css_class("ui-turning");
    let waits = Rc::new(Cell::new(false));
    area.set_draw_func(move |area, context, width, height| {
        let colour = area.color();
        let (red, green, blue) = (colour.red(), colour.green(), colour.blue());
        let ink = |strength: f64| {
            let alpha = f64::from(colour.alpha()) * strength;
            context.set_source_rgba(red.into(), green.into(), blue.into(), alpha);
        };
        context.translate(f64::from(width) / 2.0, f64::from(height) / 2.0);
        if !moves(area) {
            ink(1.0);
            context.arc(0.0, 0.0, DOT, 0.0, TAU);
            // What can't be drawn is not worth more than its absence.
            let _ = context.fill();
            return;
        }
        let now = glib::monotonic_time();
        let radius = f64::from(width.min(height)) / 2.0;
        context.set_line_width(radius / 4.5);
        context.set_line_cap(gtk::cairo::LineCap::Round);
        for spoke in 0..SPOKES {
            ink(strength(spoke, now));
            let (sin, cos) = (spoke as f64 / SPOKES as f64 * TAU).sin_cos();
            context.move_to(sin * radius * 0.45, -cos * radius * 0.45);
            context.line_to(sin * radius * 0.85, -cos * radius * 0.85);
            let _ = context.stroke();
        }
        steps_on(area, &waits, now);
    });
    area
}

/// Has `area`, drawn at `now`, drawn again with the next step ([`STEP`]) if it is seen then, for another mark that
/// moves. `waits` is that area's own, and says that this was asked for.
pub fn steps_on(area: &gtk::DrawingArea, waits: &Rc<Cell<bool>>, now: i64) {
    if !waits.replace(true) {
        next(area, waits.clone(), until_next(now));
    }
}

/// Asks for the next step in `time`, if it is seen then.
fn next(area: &gtk::DrawingArea, waits: Rc<Cell<bool>>, time: Duration) {
    let area = area.downgrade();
    glib::timeout_add_local_once(time, move || {
        let Some(area) = area.upgrade() else { return };
        if area.is_mapped() && !in_view(&area) {
            next(&area, waits, AWAY);
            return;
        }
        // Drawn with the next frame, if there is one, or when it is shown again.
        waits.set(false);
        area.queue_draw();
    });
}

/// Whether some of it is in what it scrolls in, if it does.
fn in_view(area: &gtk::DrawingArea) -> bool {
    let Some(scroller) = area.ancestor(gtk::ScrolledWindow::static_type()) else {
        return true;
    };
    let seen = graphene::Rect::new(0.0, 0.0, scroller.width() as f32, scroller.height() as f32);
    area.compute_bounds(&scroller)
        .is_none_or(|bounds| bounds.intersection(&seen).is_some())
}

/// Whether things may move: neither the desktop's animations are off nor less motion is asked for.
pub fn moves(area: &gtk::DrawingArea) -> bool {
    let settings = area.settings();
    // By name: the property is newer than the GTK the crate is built for (4.22).
    let reduced = settings
        .find_property("gtk-interface-reduced-motion")
        .map(|property| settings.property_value(property.name()))
        .and_then(|value| {
            glib::EnumValue::from_value(&value).map(|(_, value)| value.nick() == "reduce")
        })
        .unwrap_or(false);
    settings.is_gtk_enable_animations() && !reduced
}

/// How strong `spoke` is at `now`: the bright one goes round, the others fade behind it.
fn strength(spoke: i64, now: i64) -> f64 {
    let bright = now / STEP % SPOKES;
    let behind = (bright - spoke).rem_euclid(SPOKES);
    1.0 - 0.8 * behind as f64 / (SPOKES - 1) as f64
}

/// How long from `now` until another spoke is the bright one, in whole milliseconds, which is all GLib
/// waits for: cut short, it would draw the same once more, and wait again.
fn until_next(now: i64) -> Duration {
    Duration::from_millis(((STEP - now.rem_euclid(STEP)) as u64).div_ceil(1000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bright_spoke_goes_round_and_the_others_fade_behind_it() {
        let bright = |now| (0..SPOKES).find(|spoke| strength(*spoke, now) == 1.0);
        assert_eq!(bright(0), Some(0));
        assert_eq!(bright(STEP - 1), Some(0));
        assert_eq!(bright(STEP), Some(1));
        assert_eq!(bright(SPOKES * STEP), Some(0));
        assert!(strength(7, 0) > strength(6, 0));
        // The next one to be bright is the faintest, and still there.
        assert!((strength(1, 0) - 0.2).abs() < 1e-9);
        assert_eq!(until_next(0), Duration::from_micros(STEP as u64));
        assert_eq!(until_next(STEP * 5 - 1), Duration::from_millis(1));
    }

    /// It asks for no picture while nobody sees it, and for none at all with less motion. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn it_turns_only_while_it_is_seen() {
        use crate::picture::wait;

        gtk::init().expect("a display");
        let settings = gtk::Settings::default().expect("a display");
        settings.set_gtk_enable_animations(true);
        let area = turning();
        let place = gtk::Box::new(gtk::Orientation::Vertical, 0);
        place.append(&area);
        let window = gtk::Window::new();
        window.set_child(Some(&place));
        window.present();
        wait(500);
        // Each frame there is, is one of its: nothing else moves in the window.
        let clock = area.frame_clock().expect("it is shown");
        let frames = Rc::new(Cell::new(0));
        let counts = frames.clone();
        clock.connect_after_paint(move |_| counts.set(counts.get() + 1));
        let in_a_second = || {
            frames.set(0);
            wait(1000);
            frames.get()
        };
        let seen = in_a_second();
        assert!((3..=15).contains(&seen), "{seen} frames in a second");
        area.set_visible(false);
        wait(300);
        assert!(in_a_second() <= 1, "hidden");
        area.set_visible(true);
        wait(300);
        assert!(in_a_second() >= 3, "shown again");
        settings.set_gtk_enable_animations(false);
        wait(300);
        assert!(in_a_second() <= 1, "less motion");
        window.destroy();
    }
}
