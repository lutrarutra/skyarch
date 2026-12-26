//! A row that folds: what it is about, then its buttons on the same line, or under it where the
//! window is too narrow for both (a tile can be 300 px wide).

use gtk::glib;
use gtk::prelude::*;

/// Between the two on one line, and with one under the other.
const GAP: i32 = 10;
const FOLDED_GAP: i32 = 8;
/// The least width the first part keeps beside the buttons, if it could use it, at the usual text
/// size: words wrapped narrower than this are hard to read.
const COMFORT: f64 = 150.0;

/// `main`, which takes the width there is, and `side`, at the end of its line or under it. While
/// there is nothing in `side`, it takes no room.
pub fn fold(main: &impl IsA<gtk::Widget>, side: &impl IsA<gtk::Widget>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.set_layout_manager(Some(glib::Object::new::<Fold>()));
    row.set_hexpand(true);
    row.append(main);
    row.append(side);
    row
}

glib::wrapper! {
    /// Lays out a widget's first two children as [`fold`] says.
    pub struct Fold(ObjectSubclass<imp::Fold>) @extends gtk::LayoutManager;
}

mod imp {
    use gtk::subclass::prelude::*;
    use gtk::{Allocation, Orientation, SizeRequestMode, Widget, glib, prelude::*};

    use super::{COMFORT, FOLDED_GAP, GAP};

    #[derive(Debug, Default)]
    pub struct Fold;

    #[glib::object_subclass]
    impl ObjectSubclass for Fold {
        const NAME: &'static str = "SkyarchFold";
        type Type = super::Fold;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Fold {}

    impl LayoutManagerImpl for Fold {
        fn request_mode(&self, _: &Widget) -> SizeRequestMode {
            SizeRequestMode::HeightForWidth
        }

        fn measure(&self, row: &Widget, along: Orientation, width: i32) -> (i32, i32, i32, i32) {
            let Some((main, side)) = parts(row) else {
                return (0, 0, -1, -1);
            };
            let (least, natural) = if along == Orientation::Horizontal {
                let (main, side) = (size(&main, along, -1), size(&side, along, -1));
                let gap = if side.1 == 0 { 0 } else { GAP };
                (main.0.max(side.0), main.1 + gap + side.1)
            } else {
                match beside(&main, &side, width) {
                    Some((main_width, side_width)) => {
                        let main = size(&main, along, main_width);
                        let side = size(&side, along, side_width);
                        (main.0.max(side.0), main.1.max(side.1))
                    }
                    None => {
                        let (main, side) = (size(&main, along, width), size(&side, along, width));
                        (main.0 + FOLDED_GAP + side.0, main.1 + FOLDED_GAP + side.1)
                    }
                }
            };
            (least, natural, -1, -1)
        }

        fn allocate(&self, row: &Widget, width: i32, height: i32, _: i32) {
            let Some((main, side)) = parts(row) else {
                return;
            };
            match beside(&main, &side, width) {
                Some((main_width, side_width)) => {
                    main.size_allocate(&Allocation::new(0, 0, main_width, height), -1);
                    let at = width - side_width;
                    side.size_allocate(&Allocation::new(at, 0, side_width, height), -1);
                }
                None => {
                    let side_width = size(&side, Orientation::Horizontal, -1).1.min(width);
                    let side_height = size(&side, Orientation::Vertical, side_width).0;
                    let main_height = height - FOLDED_GAP - side_height;
                    main.size_allocate(&Allocation::new(0, 0, width, main_height), -1);
                    let at = main_height + FOLDED_GAP;
                    side.size_allocate(&Allocation::new(0, at, side_width, side_height), -1);
                }
            }
        }
    }

    fn parts(row: &Widget) -> Option<(Widget, Widget)> {
        let main = row.first_child()?;
        let side = main.next_sibling()?;
        Some((main, side))
    }

    /// The least and natural size.
    fn size(widget: &Widget, along: Orientation, across: i32) -> (i32, i32) {
        let (least, natural, _, _) = widget.measure(along, across);
        (least, natural)
    }

    /// The width of each on one line of `width` (negative: as wide as they like); None when they
    /// don't fit on one.
    fn beside(main: &Widget, side: &Widget, width: i32) -> Option<(i32, i32)> {
        let (least, natural) = size(main, Orientation::Horizontal, -1);
        let side = size(side, Orientation::Horizontal, -1).1;
        if side == 0 {
            return Some((if width < 0 { natural } else { width }, 0));
        }
        if width < 0 {
            return Some((natural, side));
        }
        let left = width - GAP - side;
        let comfort = (COMFORT * crate::text_scale()) as i32;
        (left >= least.max(natural.min(comfort))).then_some((left, side))
    }
}
