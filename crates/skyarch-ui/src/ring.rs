//! A ring that fills while keys are held.

use std::cell::Cell;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Align, glib};

use crate::pieces::Tone;

/// Its size, and how thick the line is, in layout pixels.
const SIZE: i32 = 64;
const LINE: f64 = 5.0;

/// Shows how long keys have been held of the time they have to be, around an icon. Nothing to the
/// accessibility tree: say it in words, beside.
#[derive(Debug, Clone)]
pub struct Ring {
    root: gtk::Overlay,
    area: gtk::DrawingArea,
    /// How much of it is full, from 0 to 1.
    full: Rc<Cell<f64>>,
    /// Which filling this is: one that was ended stops at its next frame.
    turn: Rc<Cell<u32>>,
}

impl Ring {
    pub fn new(icon_name: &str, tone: Tone) -> Ring {
        let area: gtk::DrawingArea = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .build();
        area.set_content_width(SIZE);
        area.set_content_height(SIZE);
        let full: Rc<Cell<f64>> = Rc::default();
        let drawn = full.clone();
        area.set_draw_func(move |area, context, width, height| {
            let colour = area.color();
            let (x, y) = (f64::from(width) / 2.0, f64::from(height) / 2.0);
            let radius = x.min(y) - LINE / 2.0;
            let arc = |part: f64, strength: f64| {
                let (red, green, blue) = (colour.red(), colour.green(), colour.blue());
                context.set_source_rgba(
                    red.into(),
                    green.into(),
                    blue.into(),
                    f64::from(colour.alpha()) * strength,
                );
                context.set_line_width(LINE);
                context.set_line_cap(gtk::cairo::LineCap::Round);
                context.new_path();
                context.arc(x, y, radius, -FRAC_PI_2, part.mul_add(TAU, -FRAC_PI_2));
                // What can't be drawn is not worth more than its absence.
                let _ = context.stroke();
            };
            arc(1.0, 0.18);
            if drawn.get() > 0.0 {
                arc(drawn.get(), 1.0);
            }
        });
        let image = crate::icon(icon_name);
        image.set_pixel_size(24);
        image.set_halign(Align::Center);
        image.set_valign(Align::Center);
        let root = gtk::Overlay::new();
        root.set_child(Some(&area));
        root.add_overlay(&image);
        root.set_halign(Align::Center);
        root.set_valign(Align::Center);
        root.add_css_class("ui-ring");
        tone.dress(&root);
        Ring {
            root,
            area,
            full,
            turn: Rc::default(),
        }
    }

    pub fn root(&self) -> &gtk::Overlay {
        &self.root
    }

    /// Fills it from empty, in `time`.
    pub fn fill_in(&self, time: Duration) {
        self.empty();
        let (full, turn) = (self.full.clone(), self.turn.clone());
        let mine = turn.get();
        let begun = Cell::new(None);
        self.area.add_tick_callback(move |area, clock| {
            if turn.get() != mine {
                return glib::ControlFlow::Break;
            }
            let now = clock.frame_time();
            let begun = begun.get().unwrap_or_else(|| {
                begun.set(Some(now));
                now
            });
            full.set(part(now - begun, time));
            area.queue_draw();
            if full.get() < 1.0 {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    /// Empties it at once: the keys were let go.
    pub fn empty(&self) {
        self.show(0.0);
    }

    /// Shows it filled so far, from 0 to 1.
    pub fn show(&self, full: f64) {
        self.turn.set(self.turn.get().wrapping_add(1));
        self.full.set(full.clamp(0.0, 1.0));
        self.area.queue_draw();
    }
}

/// How much of `time` the `passed` microseconds are.
fn part(passed: i64, time: Duration) -> f64 {
    let time = time.as_secs_f64();
    if time <= 0.0 {
        return 1.0;
    }
    (passed as f64 / 1e6 / time).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_full_when_the_time_has_passed() {
        let two = Duration::from_secs(2);
        assert!((part(500_000, two) - 0.25).abs() < 1e-9);
        assert!((part(9_000_000, two) - 1.0).abs() < 1e-9);
        assert!(part(-1, two).abs() < 1e-9);
        assert!((part(0, Duration::ZERO) - 1.0).abs() < 1e-9);
    }
}
