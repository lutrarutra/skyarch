//! A page that stays as wide as text reads well, in the middle of a window that is wider.

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::ObjectSubclassIsExt;

/// `child`, in the middle and no wider than `width`; as narrow as the window where that is less.
pub fn at_most(width: i32, child: &impl IsA<gtk::Widget>) -> gtk::Box {
    let layout = glib::Object::new::<AtMost>();
    layout.imp().width.set(width);
    let middle = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    middle.set_layout_manager(Some(layout));
    middle.append(child);
    middle
}

glib::wrapper! {
    /// Lays out a widget's first child as [`at_most`] says.
    pub struct AtMost(ObjectSubclass<imp::AtMost>) @extends gtk::LayoutManager;
}

mod imp {
    use std::cell::Cell;

    use gtk::subclass::prelude::*;
    use gtk::{Allocation, Orientation, SizeRequestMode, Widget, glib, prelude::*};

    #[derive(Debug, Default)]
    pub struct AtMost {
        pub width: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AtMost {
        const NAME: &'static str = "SkyarchAtMost";
        type Type = super::AtMost;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for AtMost {}

    impl LayoutManagerImpl for AtMost {
        fn request_mode(&self, _: &Widget) -> SizeRequestMode {
            SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            middle: &Widget,
            along: Orientation,
            across: i32,
        ) -> (i32, i32, i32, i32) {
            let Some(child) = middle.first_child() else {
                return (0, 0, -1, -1);
            };
            let most = self.width.get();
            if along == Orientation::Horizontal {
                let (least, natural, _, _) = child.measure(along, -1);
                return (least, natural.min(most).max(least), -1, -1);
            }
            let width = if across < 0 {
                across
            } else {
                super::inside(across, most, child.measure(Orientation::Horizontal, -1).0)
            };
            let (least, natural, _, _) = child.measure(along, width);
            (least, natural, -1, -1)
        }

        fn allocate(&self, middle: &Widget, width: i32, height: i32, _: i32) {
            let Some(child) = middle.first_child() else {
                return;
            };
            let least = child.measure(Orientation::Horizontal, -1).0;
            let inside = super::inside(width, self.width.get(), least);
            let at = (width - inside) / 2;
            child.size_allocate(&Allocation::new(at, 0, inside, height), -1);
        }
    }
}

/// How wide the child gets in `width`: at most `most`, unless it can't be that narrow.
fn inside(width: i32, most: i32, least: i32) -> i32 {
    width.min(most.max(least))
}

#[cfg(test)]
mod tests {
    use super::inside;

    #[test]
    fn a_page_is_never_wider_than_it_reads_or_the_window() {
        assert_eq!(inside(1200, 560, 300), 560);
        assert_eq!(inside(400, 560, 300), 400);
        assert_eq!(inside(1200, 560, 700), 700);
    }
}
