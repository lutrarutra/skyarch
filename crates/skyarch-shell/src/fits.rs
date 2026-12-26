//! Room for what may be longer than there is: GTK lays it out, and is told what gives way.
//!
//! - [`GoesOn`] has a scrolled window and a line that says that it goes on. All of it is shown where
//!   there is room, and else as much as there is, with the line.
//! - [`OnScreen`] holds a layer window's content to the size of the screen.
//! - [`InLines`] has small things in a row that goes on in the next line, as words do.
//! - [`SideBySide`] has buttons in a row, or one under the other where the screen is too narrow.
//!
//! All answer GTK's own questions about size, so what they say holds from the first frame on and
//! with every change of the text, its size or the width. Nothing is measured beforehand: a widget in
//! a window that isn't shown yet has no size to speak of.

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

/// `scroller` over `line`, which is there only while not all of what `scroller` holds is in view. It
/// can be made as low as `least` and the line, and is no higher than `most` and the line.
pub fn goes_on(
    scroller: &gtk::ScrolledWindow,
    line: &gtk::Label,
    least: i32,
    most: Option<i32>,
) -> gtk::Box {
    let layout: GoesOn = glib::Object::new();
    layout.imp().least.set(least);
    layout.imp().most.set(most);
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    // The bar takes its own place, and shows all the time that there is more.
    scroller.set_overlay_scrolling(false);
    scroller.set_propagate_natural_height(true);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(scroller);
    root.append(line);
    root.set_layout_manager(Some(layout));
    root
}

glib::wrapper! {
    /// Lays out what [`goes_on`] makes.
    pub struct GoesOn(ObjectSubclass<imp::GoesOn>) @extends gtk::LayoutManager;
}

glib::wrapper! {
    /// Lays out a widget's first child as high as it likes to be, but no higher than the room there
    /// is, unless it can't be that low. Where it can't be as narrow as the room, the second child is
    /// there instead of it.
    pub struct OnScreen(ObjectSubclass<imp::OnScreen>) @extends gtk::LayoutManager;
}

glib::wrapper! {
    /// Lays out a widget's children in a row at its end, or one under the other if there is less
    /// room than the row needs.
    pub struct SideBySide(ObjectSubclass<imp::SideBySide>) @extends gtk::LayoutManager;
}

impl SideBySide {
    pub fn new() -> SideBySide {
        glib::Object::new()
    }

    /// How wide the room is, None for no end of it.
    pub fn set_room(&self, room: Option<i32>) {
        if self.imp().room.replace(room) != room {
            self.layout_changed();
        }
    }
}

glib::wrapper! {
    /// Lays out a widget's children from its start, and those there is no room for in the lines below. One that is
    /// wider than all of a line gets that.
    pub struct InLines(ObjectSubclass<imp::InLines>) @extends gtk::LayoutManager;
}

impl InLines {
    pub fn new() -> InLines {
        glib::Object::new()
    }
}

/// Which of the things so wide are in one line, `between` apart, where a line is `width`.
fn lines(widths: &[i32], between: i32, width: i32) -> Vec<std::ops::Range<usize>> {
    let mut lines = Vec::new();
    let (mut from, mut taken) = (0, 0);
    for (at, wide) in widths.iter().enumerate() {
        if at > from && taken + between + wide > width {
            lines.push(from..at);
            (from, taken) = (at, *wide);
        } else {
            taken += wide + if at > from { between } else { 0 };
        }
    }
    if from < widths.len() {
        lines.push(from..widths.len());
    }
    lines
}

/// How an [`OnScreen`] was laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Laid {
    /// The size there was.
    pub width: i32,
    pub height: i32,
    /// The height that was wanted.
    pub wanted: i32,
    /// The first child is there, not the second.
    pub first: bool,
}

impl OnScreen {
    /// Calls `laid` in each layout.
    pub fn new(laid: impl Fn(Laid) + 'static) -> OnScreen {
        let layout: OnScreen = glib::Object::new();
        layout.imp().laid.replace(Some(Box::new(laid)));
        layout
    }

    /// How wide and high the room is, None for no end of it. Has it laid out again in any case.
    pub fn set_room(&self, room: Option<(i32, i32)>) {
        self.imp().room.set(room);
        self.layout_changed();
    }
}

/// The heights a [`GoesOn`] works with, at some width.
#[derive(Debug, Clone, Copy)]
struct Heights {
    /// Of the scrolled window with all it holds as high as that likes to be.
    whole: i32,
    /// Of the scrolled window with all it holds as low as that can be: lower than this, it scrolls.
    shortest: i32,
    /// Of the line, with the gap over it.
    line: i32,
}

impl Heights {
    /// The least height, and the one it likes to have.
    fn request(self, least: i32, most: Option<i32>) -> (i32, i32) {
        let natural = most.map_or(self.whole, |most| self.whole.min(most + self.line));
        (natural.min(self.shortest).min(least + self.line), natural)
    }

    /// How high the scrolled window is in `height`, and whether the line is under it.
    fn share(self, height: i32) -> (i32, bool) {
        if height >= self.shortest {
            (height.min(self.whole), false)
        } else {
            (height - self.line, true)
        }
    }
}

/// How high a layer window's content is that can be `least` high and likes to be `natural`.
fn wanted(least: i32, natural: i32, room: Option<i32>) -> i32 {
    room.map_or(natural, |room| natural.min(room)).max(least)
}

mod imp {
    use std::cell::{Cell, RefCell};
    use std::fmt;

    use gtk::subclass::prelude::*;
    use gtk::{Allocation, Label, Orientation, ScrolledWindow, SizeRequestMode, Widget};
    use gtk::{glib, prelude::*};

    use super::{Heights, Laid, lines, wanted};

    /// Between the scrolled window and the line.
    const GAP: i32 = 6;

    #[derive(Debug, Default)]
    pub struct GoesOn {
        pub least: Cell<i32>,
        pub most: Cell<Option<i32>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for GoesOn {
        const NAME: &'static str = "SkyarchGoesOn";
        type Type = super::GoesOn;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for GoesOn {}

    impl LayoutManagerImpl for GoesOn {
        fn request_mode(&self, _: &Widget) -> SizeRequestMode {
            SizeRequestMode::HeightForWidth
        }

        fn measure(&self, root: &Widget, along: Orientation, width: i32) -> (i32, i32, i32, i32) {
            let Some((scroller, line)) = parts(root) else {
                return (0, 0, -1, -1);
            };
            let (least, natural) = if along == Orientation::Horizontal {
                let (scroller, line) = (size(&scroller, along, -1), size(&line, along, -1));
                (scroller.0.max(line.0), scroller.1.max(line.0))
            } else {
                heights(&scroller, &line, width).request(self.least.get(), self.most.get())
            };
            (least, natural, -1, -1)
        }

        fn allocate(&self, root: &Widget, width: i32, height: i32, _: i32) {
            let Some((scroller, line)) = parts(root) else {
                return;
            };
            let heights = heights(&scroller, &line, width);
            let (shown, more) = heights.share(height);
            let shown = shown.max(size(&scroller, Orientation::Vertical, width).0);
            scroller.size_allocate(&Allocation::new(0, 0, width, shown), -1);
            line.set_child_visible(more);
            if more {
                let place = Allocation::new(0, shown + GAP, width, heights.line - GAP);
                line.size_allocate(&place, -1);
            }
        }
    }

    fn parts(root: &Widget) -> Option<(ScrolledWindow, Label)> {
        let scroller = root.first_child()?;
        let line = scroller.next_sibling()?;
        Some((scroller.downcast().ok()?, line.downcast().ok()?))
    }

    /// The least and natural size.
    fn size(widget: &impl IsA<Widget>, along: Orientation, across: i32) -> (i32, i32) {
        let (least, natural, _, _) = widget.measure(along, across);
        (least, natural)
    }

    fn heights(scroller: &ScrolledWindow, line: &Label, width: i32) -> Heights {
        let whole = size(scroller, Orientation::Vertical, width).1;
        // What it holds can be this much lower without scrolling.
        let gives = scroller.child().map_or(0, |held| {
            let (least, natural) = size(&held, Orientation::Vertical, width);
            natural - least
        });
        Heights {
            whole,
            shortest: whole - gives,
            line: GAP + size(line, Orientation::Vertical, width).1,
        }
    }

    /// Between two buttons.
    const BETWEEN: i32 = 8;

    #[derive(Debug, Default)]
    pub struct SideBySide {
        pub room: Cell<Option<i32>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SideBySide {
        const NAME: &'static str = "SkyarchSideBySide";
        type Type = super::SideBySide;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for SideBySide {}

    impl LayoutManagerImpl for SideBySide {
        fn request_mode(&self, _: &Widget) -> SizeRequestMode {
            SizeRequestMode::HeightForWidth
        }

        fn measure(&self, root: &Widget, along: Orientation, width: i32) -> (i32, i32, i32, i32) {
            let row = row(root);
            let sizes = children(root).map(|child| size(&child, along, -1));
            let size = if along == Orientation::Horizontal {
                if self.room.get().is_none_or(|room| row <= room) {
                    row
                } else {
                    sizes.map(|(least, _)| least).max().unwrap_or_default()
                }
            } else if width < 0 || row <= width {
                sizes.map(|(_, natural)| natural).max().unwrap_or_default()
            } else {
                sizes.map(|(_, natural)| natural + BETWEEN).sum::<i32>() - BETWEEN
            };
            (size, size, -1, -1)
        }

        fn allocate(&self, root: &Widget, width: i32, height: i32, _: i32) {
            let row = row(root);
            let (mut left, mut top) = (width - row, 0);
            for child in children(root) {
                if row <= width {
                    let wide = size(&child, Orientation::Horizontal, -1).1;
                    child.size_allocate(&Allocation::new(left, 0, wide, height), -1);
                    left += wide + BETWEEN;
                } else {
                    let high = size(&child, Orientation::Vertical, -1).1;
                    child.size_allocate(&Allocation::new(0, top, width, high), -1);
                    top += high + BETWEEN;
                }
            }
        }
    }

    fn children(root: &Widget) -> impl Iterator<Item = Widget> {
        std::iter::successors(root.first_child(), WidgetExt::next_sibling)
    }

    /// How wide the children are in a row.
    fn row(root: &Widget) -> i32 {
        let widths = children(root).map(|child| size(&child, Orientation::Horizontal, -1).1);
        (widths.map(|width| width + BETWEEN).sum::<i32>() - BETWEEN).max(0)
    }

    /// Between two lines.
    const LINES: i32 = 6;

    #[derive(Debug, Default)]
    pub struct InLines;

    #[glib::object_subclass]
    impl ObjectSubclass for InLines {
        const NAME: &'static str = "SkyarchInLines";
        type Type = super::InLines;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for InLines {}

    /// A line's children, each with its width, and how high the line is.
    type Line = (Vec<(Widget, i32)>, i32);

    fn in_lines(root: &Widget, width: i32) -> Vec<Line> {
        let there: Vec<Widget> = children(root)
            .filter(|child| child.should_layout())
            .collect();
        let wide = |child: &Widget| {
            let (least, natural) = size(child, Orientation::Horizontal, -1);
            natural.min(width).max(least)
        };
        let widths: Vec<i32> = there.iter().map(wide).collect();
        let line = |line: std::ops::Range<usize>| -> Line {
            let held: Vec<(Widget, i32)> = line.map(|at| (there[at].clone(), widths[at])).collect();
            let highs = held
                .iter()
                .map(|(child, wide)| size(child, Orientation::Vertical, *wide).1);
            let high = highs.max().unwrap_or_default();
            (held, high)
        };
        lines(&widths, BETWEEN, width)
            .into_iter()
            .map(line)
            .collect()
    }

    impl LayoutManagerImpl for InLines {
        fn request_mode(&self, _: &Widget) -> SizeRequestMode {
            SizeRequestMode::HeightForWidth
        }

        fn measure(&self, root: &Widget, along: Orientation, width: i32) -> (i32, i32, i32, i32) {
            if along == Orientation::Horizontal {
                let there = children(root).filter(|child| child.should_layout());
                let sizes: Vec<(i32, i32)> = there.map(|child| size(&child, along, -1)).collect();
                let least = sizes.iter().map(|(least, _)| *least).max();
                let row = sizes
                    .iter()
                    .map(|(_, natural)| natural + BETWEEN)
                    .sum::<i32>()
                    - BETWEEN;
                return (least.unwrap_or_default(), row.max(0), -1, -1);
            }
            let width = if width < 0 { i32::MAX / 2 } else { width };
            let lines = in_lines(root, width);
            let high = lines.iter().map(|(_, high)| high + LINES).sum::<i32>() - LINES;
            (high.max(0), high.max(0), -1, -1)
        }

        fn allocate(&self, root: &Widget, width: i32, _: i32, _: i32) {
            let mut top = 0;
            for (held, high) in in_lines(root, width) {
                let mut left = 0;
                for (child, wide) in held {
                    child.size_allocate(&Allocation::new(left, top, wide, high), -1);
                    left += wide + BETWEEN;
                }
                top += high + LINES;
            }
        }
    }

    type Heard = Box<dyn Fn(Laid)>;

    #[derive(Default)]
    pub struct OnScreen {
        pub room: Cell<Option<(i32, i32)>>,
        pub laid: RefCell<Option<Heard>>,
    }

    impl fmt::Debug for OnScreen {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            let mut shown = f.debug_struct("OnScreen");
            shown.field("room", &self.room).finish_non_exhaustive()
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for OnScreen {
        const NAME: &'static str = "SkyarchOnScreen";
        type Type = super::OnScreen;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for OnScreen {}

    impl OnScreen {
        /// The child that is there, and whether it is the first.
        fn held(&self, root: &Widget) -> Option<(Widget, bool)> {
            let first = root.first_child()?;
            let least = size(&first, Orientation::Horizontal, -1).0;
            if self.room.get().is_none_or(|(width, _)| least <= width) {
                return Some((first, true));
            }
            Some((first.next_sibling()?, false))
        }

        fn wanted(&self, held: &Widget, width: i32) -> i32 {
            let (least, natural) = size(held, Orientation::Vertical, width);
            wanted(least, natural, self.room.get().map(|(_, height)| height))
        }
    }

    impl LayoutManagerImpl for OnScreen {
        fn request_mode(&self, _: &Widget) -> SizeRequestMode {
            SizeRequestMode::HeightForWidth
        }

        fn measure(&self, root: &Widget, along: Orientation, width: i32) -> (i32, i32, i32, i32) {
            let Some((held, _)) = self.held(root) else {
                return (0, 0, -1, -1);
            };
            if along == Orientation::Horizontal {
                let (least, natural) = size(&held, along, -1);
                return (least, natural, -1, -1);
            }
            // The window is as low as it can be, so it can't be lower than this.
            let wanted = self.wanted(&held, width);
            (wanted, wanted, -1, -1)
        }

        fn allocate(&self, root: &Widget, width: i32, height: i32, _: i32) {
            let Some((held, first)) = self.held(root) else {
                return;
            };
            let mut child = root.first_child();
            while let Some(one) = child {
                one.set_child_visible(one == held);
                child = one.next_sibling();
            }
            let wanted = self.wanted(&held, width);
            // For a frame the window may still have the height it had.
            let least = size(&held, Orientation::Vertical, width).0;
            let given = height.clamp(least, wanted);
            held.size_allocate(&Allocation::new(0, 0, width, given), -1);
            if let Some(laid) = self.laid.borrow().as_ref() {
                laid(Laid {
                    width,
                    height,
                    wanted,
                    first,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_of_it_is_shown_where_there_is_room() {
        let command = Heights {
            whole: 200,
            shortest: 200,
            line: 24,
        };
        assert_eq!(command.request(72, None), (96, 200));
        assert_eq!(command.share(200), (200, false));
        assert_eq!(command.share(900), (200, false));
        assert_eq!(command.share(199), (175, true));
        assert_eq!(command.share(96), (72, true));
        // Next to nothing, or little more than the most: whole, as the line would take that too.
        for (whole, most) in [(42, 160), (96, 160), (180, 160)] {
            let short = Heights {
                whole,
                shortest: whole,
                line: 24,
            };
            let (least, natural) = short.request(72, Some(most));
            assert_eq!((least, natural), (whole.min(96), whole));
            assert_eq!(short.share(natural), (whole, false));
        }
        // More than the most.
        let (_, natural) = command.request(72, Some(160));
        assert_eq!(command.share(natural), (160, true));
    }

    #[test]
    fn what_is_in_it_gives_way_before_it_scrolls() {
        // A command 500 high that can be 96, and 100 of other things.
        let upper = Heights {
            whole: 600,
            shortest: 196,
            line: 24,
        };
        assert_eq!(upper.request(44, None), (68, 600));
        assert_eq!(upper.share(600), (600, false));
        assert_eq!(upper.share(300), (300, false));
        assert_eq!(upper.share(196), (196, false));
        assert_eq!(upper.share(195), (171, true));
    }

    #[test]
    fn what_has_no_room_goes_into_the_next_line() {
        let held = |widths: &[i32]| -> Vec<usize> {
            let lines = lines(widths, 8, 100);
            lines.iter().map(ExactSizeIterator::len).collect()
        };
        assert!(held(&[]).is_empty());
        assert_eq!(held(&[40, 52]), [2]);
        assert_eq!(held(&[40, 53, 10]), [1, 2]);
        assert_eq!(held(&[100, 100, 1]), [1, 1, 1]);
    }

    #[test]
    fn a_window_is_no_higher_than_the_screen() {
        assert_eq!(wanted(150, 400, None), 400);
        assert_eq!(wanted(150, 400, Some(1000)), 400);
        assert_eq!(wanted(150, 400, Some(360)), 360);
        assert_eq!(wanted(150, 400, Some(100)), 150);
    }
}
