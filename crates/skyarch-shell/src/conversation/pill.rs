//! The mark on a skill that is called in what the person writes, and in what they sent: a pill behind its name, and
//! the name in the accent. It is drawn over the text, which stays where it is. The name of one that is off has a
//! grey pill and keeps its colour, as it does nothing yet.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{cairo, gdk, glib, graphene, pango};

use super::skills::{self, Call};
use skyarch_settings::logo::looks_dark;

/// How far it goes beyond the name to each side: less than a space, so it covers nothing beside it.
const BESIDE: f64 = 2.0;
const CORNER: f64 = 5.0;
/// How much of the colour is in it, on light and on dark.
const TINT: (f64, f64) = (0.14, 0.24);

/// What is marked, and with which colour the text was last.
#[derive(Default)]
struct Marked {
    calls: RefCell<Vec<Call>>,
    colour: Cell<Option<gdk::RGBA>>,
}

/// The text whose names are marked.
#[derive(Clone)]
enum On {
    Entry(gtk::Entry),
    Label(gtk::Label),
}

impl On {
    fn set_attributes(&self, attributes: &pango::AttrList) {
        match self {
            On::Entry(entry) => entry.set_attributes(attributes),
            On::Label(label) => label.set_attributes(Some(attributes)),
        }
    }

    /// Where the text `at` these bytes is in `area`: once for each line it is on.
    fn places(&self, area: &gtk::DrawingArea, at: &Range<usize>) -> Vec<graphene::Rect> {
        match self {
            On::Entry(entry) => entry_place(entry, area, at).into_iter().collect(),
            On::Label(label) => label_places(label, area, at),
        }
    }
}

fn entry_place(
    entry: &gtk::Entry,
    area: &gtk::DrawingArea,
    at: &Range<usize>,
) -> Option<graphene::Rect> {
    let text = entry.delegate().and_downcast::<gtk::Text>()?;
    let written = text.text();
    let place = |byte: usize| {
        let position = written.get(..byte)?.chars().count();
        Some(text.compute_cursor_extents(position).0)
    };
    let (begin, end) = (place(at.start)?, place(at.end)?);
    let bounds = text.compute_bounds(area)?;
    // The text scrolls under the field's edges.
    let left = f64::from(begin.x()).max(0.0) as f32;
    let right = end.x().min(text.width() as f32);
    (right > left).then(|| {
        graphene::Rect::new(
            bounds.x() + left,
            bounds.y() + begin.y(),
            right - left,
            begin.height(),
        )
    })
}

fn label_places(
    label: &gtk::Label,
    area: &gtk::DrawingArea,
    at: &Range<usize>,
) -> Vec<graphene::Rect> {
    let Some(bounds) = label.compute_bounds(area) else {
        return Vec::new();
    };
    // The bounds are those of what is drawn, border and all; the offsets count from within.
    let origin = label.compute_point(area, &graphene::Point::zero());
    let origin = origin.unwrap_or_else(|| graphene::Point::new(bounds.x(), bounds.y()));
    let (layout, (left, top)) = (label.layout(), label.layout_offsets());
    let units = |units: i32| units as f32 / pango::SCALE as f32;
    let mut places: Vec<graphene::Rect> = Vec::new();
    let text = layout.text();
    let letters = text.get(at.clone()).unwrap_or_default().char_indices();
    for (letter, _) in letters {
        let place = layout.index_to_pos((at.start + letter) as i32);
        let place = graphene::Rect::new(
            origin.x() + left as f32 + units(place.x()),
            origin.y() + top as f32 + units(place.y()),
            units(place.width()),
            units(place.height()),
        );
        match places.last_mut() {
            Some(line) if (line.y() - place.y()).abs() < 1.0 => *line = line.union(&place),
            _ => places.push(place),
        }
    }
    places
}

/// The text in the accent where a skill is called.
fn attributes(calls: &[Call], colour: &gdk::RGBA) -> pango::AttrList {
    let list = pango::AttrList::new();
    let of = |part: f32| (part.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
    for call in calls.iter().filter(|call| !call.off) {
        let (red, green, blue) = (of(colour.red()), of(colour.green()), of(colour.blue()));
        let mut accent = pango::AttrColor::new_foreground(red, green, blue);
        accent.set_start_index(call.at.start as u32);
        accent.set_end_index(call.at.end as u32);
        list.insert(accent);
    }
    list
}

fn draw(cairo: &cairo::Context, place: &graphene::Rect) -> Result<(), cairo::Error> {
    use std::f64::consts::FRAC_PI_2;
    let (x, y) = (f64::from(place.x()) - BESIDE, f64::from(place.y()));
    let (width, height) = (
        f64::from(place.width()) + 2.0 * BESIDE,
        f64::from(place.height()),
    );
    let corner = CORNER.min(height / 2.0).min(width / 2.0);
    cairo.new_sub_path();
    for (turn, (x, y)) in [
        (x + width - corner, y + corner),
        (x + width - corner, y + height - corner),
        (x + corner, y + height - corner),
        (x + corner, y + corner),
    ]
    .into_iter()
    .enumerate()
    {
        let from = FRAC_PI_2 * (turn as f64 - 1.0);
        cairo.arc(x, y, corner, from, from + FRAC_PI_2);
    }
    cairo.close_path();
    cairo.fill()
}

/// `text` in an overlay that marks what is `marked` in it.
fn marking(on: On, text: &impl IsA<gtk::Widget>, marked: &Rc<Marked>) -> gtk::Overlay {
    let area = gtk::DrawingArea::new();
    area.add_css_class("skill-pill");
    area.set_can_target(false);
    area.set_accessible_role(gtk::AccessibleRole::Presentation);
    let shown = marked.clone();
    area.set_draw_func(move |area, cairo, _, _| {
        let calls = shown.calls.borrow();
        if calls.is_empty() {
            return;
        }
        let colour = area.color();
        // The desktop went dark or light, or has another accent, which the area is told first.
        if shown.colour.replace(Some(colour)) != Some(colour) {
            let (on, shown) = (on.clone(), shown.clone());
            glib::idle_add_local_once(move || {
                on.set_attributes(&attributes(&shown.calls.borrow(), &colour));
            });
        }
        let tint = if looks_dark() { TINT.1 } else { TINT.0 };
        for call in calls.iter() {
            let part = |part: f32| match call.off {
                true => 0.5,
                false => f64::from(part),
            };
            let (red, green, blue) = (
                part(colour.red()),
                part(colour.green()),
                part(colour.blue()),
            );
            cairo.set_source_rgba(red, green, blue, tint);
            for place in on.places(area, &call.at) {
                // It can't be drawn: then the name is only in the accent.
                let _ = draw(cairo, &place);
            }
        }
    });
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(text));
    overlay.add_overlay(&area);
    overlay
}

/// A field in which the skills are marked that its text calls, as it is written.
pub struct Pill {
    /// The field with its marks.
    pub root: gtk::Overlay,
    off: Rc<Cell<bool>>,
    mark: Rc<dyn Fn()>,
}

impl Pill {
    pub fn over_entry(entry: &gtk::Entry) -> Pill {
        let marked = Rc::<Marked>::default();
        let off = Rc::<Cell<bool>>::default();
        let root = marking(On::Entry(entry.clone()), entry, &marked);
        root.set_hexpand(entry.hexpands());
        let (field, over, none) = (entry.downgrade(), root.downgrade(), off.clone());
        let mark: Rc<dyn Fn()> = Rc::new(move || {
            let (Some(entry), Some(over)) = (field.upgrade(), over.upgrade()) else {
                return;
            };
            let calls = match none.get() {
                true => Vec::new(),
                false => skills::calls(&entry.text()),
            };
            let Some(area) = over.last_child() else {
                return;
            };
            if *marked.calls.borrow() != calls {
                let colour = area.color();
                marked.colour.set(Some(colour));
                entry.set_attributes(&attributes(&calls, &colour));
                marked.calls.replace(calls);
            }
            area.queue_draw();
        });
        skills::follow(&mark);
        let marks = mark.clone();
        entry.connect_changed(move |_| marks());
        if let Some(text) = entry.delegate().and_downcast::<gtk::Text>() {
            let over = root.downgrade();
            text.connect_scroll_offset_notify(move |_| {
                if let Some(area) = over.upgrade().and_then(|over| over.last_child()) {
                    area.queue_draw();
                }
            });
        }
        mark();
        Pill { root, off, mark }
    }

    /// Has it mark nothing, or mark again.
    pub fn is_off(&self, off: bool) {
        self.off.set(off);
        (self.mark)();
    }
}

/// The message `label`, in which the skills `ids` are marked that it was sent with.
pub fn over_label(label: &gtk::Label, ids: &[String]) -> gtk::Widget {
    let calls = skills::sent(&label.text(), ids);
    if calls.is_empty() {
        return label.clone().upcast();
    }
    let marked = Rc::new(Marked::default());
    marked.calls.replace(calls);
    let overlay = marking(On::Label(label.clone()), label, &marked);
    overlay.set_halign(label.halign());
    overlay.upcast()
}
