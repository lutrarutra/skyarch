//! The mark of how an agent stands, the same wherever one shows: on a developer agent's logo in the bar (`coders`), at a
//! workspace's number for skyarch's own chats, on their tabs, in the bar's middle and on the map of all workspaces.
//!
//! Its shape and its colour say two things (theme.css, `.sign`). A ring that turns: something of it still runs. A filled
//! circle: nothing does. Gray is nothing new, blue an answer that wasn't read, green read and at rest, yellow a wait for
//! the person, red an error. A small gray dot is one that nothing more is known of.

use std::cell::Cell;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{cairo, glib};
use skyarch_ui::{moves, steps_on};

/// The most pressing first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sign {
    /// For an answer, or a permission.
    Waits,
    /// Its last turn did.
    Failed,
    /// Done, and the person hasn't seen it.
    Unread,
    /// Always with something that runs.
    Works,
    /// Never with it: that is [`Sign::Works`].
    Ready,
    /// It runs, and says no more.
    Unknown,
}

impl Sign {
    const ALL: [Sign; 6] = [
        Sign::Waits,
        Sign::Failed,
        Sign::Unread,
        Sign::Works,
        Sign::Ready,
        Sign::Unknown,
    ];

    /// Its class in the stylesheet.
    pub fn class(self) -> &'static str {
        match self {
            Sign::Waits => "waits",
            Sign::Failed => "failed",
            Sign::Unread => "unread",
            Sign::Works => "works",
            Sign::Ready => "ready",
            Sign::Unknown => "unknown",
        }
    }

    /// Whether it asks the person to look.
    pub fn calls(self) -> bool {
        self <= Sign::Unread
    }
}

/// Its size on a logo, in layout pixels, which is also what it is drawn for.
pub const SIZE: i32 = 11;
/// A round of the turning ring, in steps of a tenth of a second.
const ROUND: i64 = 14;

/// A mark that can change.
#[derive(Clone)]
pub struct Badge {
    area: gtk::DrawingArea,
    /// And whether something of it still runs.
    sign: Rc<Cell<Option<(Sign, bool)>>>,
}

impl Badge {
    /// `size` layout pixels wide and high, and nothing to see until [`Badge::set`]. Nothing to the accessibility tree
    /// either: say it in words, beside.
    pub fn new(size: i32) -> Badge {
        let area: gtk::DrawingArea = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .build();
        area.add_css_class("sign");
        area.set_content_width(size);
        area.set_content_height(size);
        area.set_halign(gtk::Align::Center);
        area.set_valign(gtk::Align::Center);
        area.set_visible(false);
        // Clicks are for what it is on.
        area.set_can_target(false);
        let sign: Rc<Cell<Option<(Sign, bool)>>> = Rc::default();
        let (shown, waits) = (sign.clone(), Rc::new(Cell::new(false)));
        area.set_draw_func(move |area, context, width, height| {
            let Some((sign, runs)) = shown.get() else {
                return;
            };
            let colour = area.color();
            let ink = |strength: f32| {
                let [red, green, blue] = [colour.red(), colour.green(), colour.blue()];
                let alpha = f64::from(colour.alpha() * strength);
                context.set_source_rgba(red.into(), green.into(), blue.into(), alpha);
            };
            context.translate(f64::from(width) / 2.0, f64::from(height) / 2.0);
            let scale = f64::from(width.min(height)) / f64::from(SIZE);
            context.scale(scale, scale);
            let now = glib::monotonic_time();
            // What can't be drawn is not worth more than its absence.
            let _ = draw(context, Shape::of(sign, runs), &ink, now);
            if Shape::of(sign, runs) == Shape::Ring && moves(area) {
                steps_on(area, &waits, now);
            }
        });
        Badge { area, sign }
    }

    /// One that stays as it is.
    pub fn of(sign: Sign, runs: bool, size: i32) -> Badge {
        let badge = Badge::new(size);
        badge.set(Some(sign), runs);
        badge
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    /// `runs`: something of it still does, whatever its colour says.
    pub fn set(&self, sign: Option<Sign>, runs: bool) {
        let new = sign.map(|sign| (sign, runs));
        if self.sign.replace(new) == new {
            return;
        }
        for each in Sign::ALL {
            self.area.remove_css_class(each.class());
        }
        if let Some(sign) = sign {
            self.area.add_css_class(sign.class());
        }
        self.area.set_visible(sign.is_some());
        self.area.queue_draw();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Ring,
    Circle,
    Dot,
}

impl Shape {
    fn of(sign: Sign, runs: bool) -> Shape {
        match sign {
            Sign::Unknown => Shape::Dot,
            Sign::Works => Shape::Ring,
            _ if runs => Shape::Ring,
            _ => Shape::Circle,
        }
    }
}

fn draw(
    context: &cairo::Context,
    shape: Shape,
    ink: &dyn Fn(f32),
    now: i64,
) -> Result<(), cairo::Error> {
    ink(1.0);
    match shape {
        Shape::Circle => {
            context.arc(0.0, 0.0, 4.2, 0.0, TAU);
            context.fill()
        }
        Shape::Dot => {
            context.arc(0.0, 0.0, 2.2, 0.0, TAU);
            context.fill()
        }
        Shape::Ring => {
            context.set_line_width(1.9);
            ink(0.35);
            context.arc(0.0, 0.0, 3.9, 0.0, TAU);
            context.stroke()?;
            ink(1.0);
            context.set_line_cap(cairo::LineCap::Round);
            let from = angle(now);
            context.arc(0.0, 0.0, 3.9, from, from + FRAC_PI_2);
            context.stroke()
        }
    }
}

/// Where the bright quarter begins at `now`, in microseconds.
fn angle(now: i64) -> f64 {
    let step = now.div_euclid(skyarch_ui::STEP).rem_euclid(ROUND);
    step as f64 / ROUND as f64 * TAU - FRAC_PI_2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_needs_the_person_comes_first() {
        let mut all = Sign::ALL;
        all.reverse();
        all.sort();
        assert_eq!(all, Sign::ALL);
        let calls: Vec<Sign> = all.into_iter().filter(|sign| sign.calls()).collect();
        assert_eq!(calls, [Sign::Waits, Sign::Failed, Sign::Unread]);
    }

    #[test]
    fn a_ring_is_what_still_runs() {
        for sign in [Sign::Waits, Sign::Failed, Sign::Unread] {
            assert_eq!(Shape::of(sign, true), Shape::Ring);
            assert_eq!(Shape::of(sign, false), Shape::Circle);
        }
        assert_eq!(Shape::of(Sign::Works, false), Shape::Ring);
        assert_eq!(Shape::of(Sign::Ready, false), Shape::Circle);
        assert_eq!(Shape::of(Sign::Unknown, true), Shape::Dot);
    }

    #[test]
    fn the_ring_goes_round_in_steps() {
        assert_eq!(angle(0), angle(skyarch_ui::STEP - 1));
        assert!(angle(skyarch_ui::STEP) > angle(0));
        assert_eq!(angle(0), angle(skyarch_ui::STEP * ROUND));
    }
}
