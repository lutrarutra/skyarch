//! A frozen screen, with what is chosen on it: the rest is dimmed.

use gtk::glib;
use gtk::graphene::{Point, Rect, Size};
use gtk::prelude::*;
use gtk::subclass::prelude::ObjectSubclassIsExt;

/// What to show over the picture, in the widget's coordinates.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct View {
    /// What isn't dimmed. None: all is.
    pub chosen: Option<Rect>,
    /// The radius of its corners.
    pub radius: f32,
    /// It has a shade of the accent colour, as what a click takes.
    pub shaded: bool,
    /// It has handles to be resized by.
    pub handles: bool,
    /// Beside it.
    pub words: Option<String>,
}

glib::wrapper! {
    /// See the module's documentation.
    pub struct Stage(ObjectSubclass<imp::Stage>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Stage {
    /// Of `texture`, over all of the widget.
    pub fn new(texture: gtk::gdk::Texture) -> Stage {
        let stage: Stage = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Img)
            .build();
        stage.imp().texture.replace(Some(texture));
        stage.add_css_class("screenshot-stage");
        stage.set_focusable(true);
        stage.set_hexpand(true);
        stage.set_vexpand(true);
        stage
    }

    pub fn view(&self, view: View) {
        if *self.imp().view.borrow() != view {
            self.imp().view.replace(view);
            self.queue_draw();
        }
    }
}

mod imp {
    use std::cell::RefCell;

    use gtk::graphene::{Point, Rect, Size};
    use gtk::subclass::prelude::*;
    use gtk::{gdk, glib, gsk, prelude::*};

    use super::View;

    /// How thick the outline is, and how large a handle, in layout pixels.
    const LINE: f32 = 1.5;
    const HANDLE: f32 = 10.0;
    /// From what is chosen to the words beside it, and around those.
    const GAP: f32 = 8.0;
    const PAD: (f32, f32) = (8.0, 4.0);
    const DIM: gdk::RGBA = gdk::RGBA::new(0.0, 0.0, 0.0, 0.42);
    const GROUND: gdk::RGBA = gdk::RGBA::new(0.0, 0.0, 0.0, 0.78);
    const CORNERS: [(f32, f32); 8] = [
        (0.0, 0.0),
        (0.5, 0.0),
        (1.0, 0.0),
        (0.0, 0.5),
        (1.0, 0.5),
        (0.0, 1.0),
        (0.5, 1.0),
        (1.0, 1.0),
    ];

    #[derive(Debug, Default)]
    pub struct Stage {
        pub texture: RefCell<Option<gdk::Texture>>,
        pub view: RefCell<View>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Stage {
        const NAME: &'static str = "SkyarchScreenshotStage";
        type Type = super::Stage;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Stage {}

    impl WidgetImpl for Stage {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let stage = self.obj();
            let (width, height) = (stage.width() as f32, stage.height() as f32);
            let all = Rect::new(0.0, 0.0, width, height);
            if let Some(texture) = &*self.texture.borrow() {
                snapshot.append_texture(texture, &all);
            }
            let view = self.view.borrow();
            let Some(chosen) = view.chosen else {
                snapshot.append_color(&DIM, &all);
                return;
            };
            let fill = |round: &gsk::RoundedRect, colour: &gdk::RGBA| {
                snapshot.push_rounded_clip(round);
                snapshot.append_color(colour, round.bounds());
                snapshot.pop();
            };
            let round = gsk::RoundedRect::from_rect(chosen, view.radius);
            // All around it.
            snapshot.push_mask(gsk::MaskMode::InvertedAlpha);
            fill(&round, &gdk::RGBA::BLACK);
            snapshot.pop();
            snapshot.append_color(&DIM, &all);
            snapshot.pop();

            let accent = stage.color();
            if view.shaded {
                fill(&round, &accent.with_alpha(0.22));
            }
            // Around what is taken, and along the screen's edge where that is all of it.
            let line = chosen.inset_r(-LINE, -LINE);
            let line = line.intersection(&all).unwrap_or(chosen);
            let radius = match view.radius {
                0.0 => 0.0,
                radius => radius + LINE,
            };
            let line = gsk::RoundedRect::from_rect(line, radius);
            snapshot.append_border(&line, &[LINE; 4], &[accent; 4]);
            if view.handles {
                for (across, down) in CORNERS {
                    let x = chosen.x() + chosen.width() * across - HANDLE / 2.0;
                    let y = chosen.y() + chosen.height() * down - HANDLE / 2.0;
                    let at = Rect::new(x, y, HANDLE, HANDLE);
                    let round = gsk::RoundedRect::from_rect(at, HANDLE / 2.0);
                    fill(&round, &gdk::RGBA::WHITE);
                    snapshot.append_border(&round, &[2.0; 4], &[accent; 4]);
                }
            }
            if let Some(words) = &view.words {
                let layout = stage.create_pango_layout(Some(words));
                let (wide, high) = layout.pixel_size();
                let size = Size::new(wide as f32 + 2.0 * PAD.0, high as f32 + 2.0 * PAD.1);
                let at = super::beside(&chosen, &size, &all, GAP);
                let ground = Rect::new(at.x(), at.y(), size.width(), size.height());
                fill(&gsk::RoundedRect::from_rect(ground, 6.0), &GROUND);
                snapshot.save();
                snapshot.translate(&Point::new(at.x() + PAD.0, at.y() + PAD.1));
                snapshot.append_layout(&layout, &gdk::RGBA::WHITE);
                snapshot.restore();
            }
        }
    }
}

/// Where words of that `size` go: under what is `chosen`, at its right end; over it where there is no room, and else in
/// it.
fn beside(chosen: &Rect, size: &Size, all: &Rect, gap: f32) -> Point {
    let right = chosen.x() + chosen.width();
    let bottom = chosen.y() + chosen.height();
    let x = (right - size.width()).clamp(0.0, (all.width() - size.width()).max(0.0));
    if bottom + gap + size.height() <= all.height() {
        return Point::new(x, bottom + gap);
    }
    let over = chosen.y() - gap - size.height();
    if over >= 0.0 {
        return Point::new(x, over);
    }
    Point::new((x - gap).max(0.0), (bottom - gap - size.height()).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_stands_where_there_is_room() {
        let all = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let at = |x, y, width, height| {
            let chosen = Rect::new(x, y, width, height);
            let at = beside(&chosen, &Size::new(100.0, 20.0), &all, 8.0);
            (at.x(), at.y())
        };
        assert_eq!(at(300.0, 200.0, 400.0, 300.0), (600.0, 508.0));
        assert_eq!(at(300.0, 200.0, 400.0, 590.0), (600.0, 172.0));
        assert_eq!(at(0.0, 0.0, 1000.0, 800.0), (892.0, 772.0));
        assert_eq!(at(0.0, 10.0, 20.0, 20.0), (0.0, 38.0));
    }
}
