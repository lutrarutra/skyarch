//! How many entries fit at the bar's end. What doesn't goes behind the arrow, so that nothing lies over
//! the agent's status or the workspaces: on a narrow or scaled screen, with large text, or with many
//! apps.

use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

/// Between two entries.
const GAP: i32 = 2;
/// The width of a bar that has room for no more than the arrow, at the usual text size, and how much of
/// what is beyond that the entries may insist on. The rest is for the workspaces and the agent's goal.
const NARROW: f64 = 1000.0;
const SHARE: f64 = 0.6;

/// How an entry is to be laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Want {
    /// None: always behind the arrow. Else which goes first where there is no room, the lowest.
    pub rank: Option<u8>,
}

/// Which of the entries, so wide each, are in the bar.
fn fit(entries: &[(i32, Want)], arrow: i32, room: i32) -> Vec<bool> {
    let mut shown: Vec<bool> = entries
        .iter()
        .map(|(_, want)| want.rank.is_some())
        .collect();
    while width(entries, &shown, arrow) > room {
        let in_bar = entries.iter().enumerate().filter(|(at, _)| shown[*at]);
        // Of the same rank the last goes first.
        let last = in_bar.min_by_key(|(at, (_, want))| (want.rank, std::cmp::Reverse(*at)));
        let Some((at, _)) = last else { break };
        shown[at] = false;
    }
    shown
}

/// How wide it is with those shown, and with the arrow if some aren't.
fn width(entries: &[(i32, Want)], shown: &[bool], arrow: i32) -> i32 {
    let widths = entries.iter().zip(shown).filter(|(_, shown)| **shown);
    let mut widths: Vec<i32> = widths.map(|((width, _), _)| *width).collect();
    if shown.contains(&false) {
        widths.push(arrow);
    }
    widths.iter().sum::<i32>() + GAP * (widths.len() as i32 - 1).max(0)
}

/// How much width the entries insist on in a bar so wide, before the agent's goal gets shorter.
fn share(bar: i32, text: f64) -> i32 {
    ((f64::from(bar) - NARROW * text.max(1.0)) * SHARE).max(0.0) as i32
}

glib::wrapper! {
    /// Lays out the arrow, a widget's first child, and the entries after it, in a row.
    pub struct Fit(ObjectSubclass<imp::Fit>) @extends gtk::LayoutManager;
}

impl Fit {
    /// For a bar so wide.
    pub fn new(bar: i32) -> Fit {
        let fit: Fit = glib::Object::new();
        fit.imp().bar.set(bar);
        fit
    }

    /// How each child after the arrow is to be laid out, in their order.
    pub fn set_wants(&self, wants: Vec<Want>) {
        self.imp().wants.replace(wants);
        self.layout_changed();
    }

    /// The bar is so wide now.
    pub fn set_bar(&self, width: i32) {
        self.imp().bar.set(width);
        self.layout_changed();
    }

    /// Has `heard` called once others are behind the arrow than before.
    pub fn connect_folded(&self, heard: impl Fn() + 'static) {
        self.imp().heard.replace(Some(Rc::new(heard)));
    }
}

mod imp {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use gtk::subclass::prelude::*;
    use gtk::{Allocation, Orientation, SizeRequestMode, Widget, glib, prelude::*};

    use super::{GAP, Want, fit, share, width};

    #[derive(Default)]
    pub struct Fit {
        pub bar: Cell<i32>,
        pub wants: RefCell<Vec<Want>>,
        pub heard: RefCell<Option<Rc<dyn Fn()>>>,
    }

    impl std::fmt::Debug for Fit {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Fit")
                .field("wants", &self.wants)
                .finish_non_exhaustive()
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Fit {
        const NAME: &'static str = "SkyarchStatusFit";
        type Type = super::Fit;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Fit {}

    impl Fit {
        /// The arrow, the entries, and each one's width.
        fn children(&self, root: &Widget) -> Option<Children> {
            let arrow = root.first_child()?;
            let mut entries = Vec::new();
            let mut next = arrow.next_sibling();
            while let Some(entry) = next {
                next = entry.next_sibling();
                entries.push(entry);
            }
            let wants = self.wants.borrow();
            let want = |at: usize| wants.get(at).copied().unwrap_or(Want { rank: None });
            let widths = entries.iter().enumerate();
            let widths = widths.map(|(at, entry)| (natural(entry), want(at)));
            let widths = widths.collect();
            Some((arrow, entries, widths))
        }
    }

    type Children = (Widget, Vec<Widget>, Vec<(i32, Want)>);

    fn natural(widget: &Widget) -> i32 {
        widget.measure(Orientation::Horizontal, -1).1
    }

    impl LayoutManagerImpl for Fit {
        fn request_mode(&self, _: &Widget) -> SizeRequestMode {
            SizeRequestMode::ConstantSize
        }

        fn measure(&self, root: &Widget, along: Orientation, _: i32) -> (i32, i32, i32, i32) {
            let Some((arrow, entries, widths)) = self.children(root) else {
                return (0, 0, -1, -1);
            };
            if along == Orientation::Vertical {
                let all = entries.iter().chain([&arrow]);
                let height = all.map(|child| child.measure(along, -1).1).max();
                let height = height.unwrap_or(0);
                return (height, height, -1, -1);
            }
            if entries.is_empty() {
                return (0, 0, -1, -1);
            }
            let arrow = natural(&arrow);
            let all = fit(&widths, arrow, i32::MAX);
            let most = width(&widths, &all, arrow);
            // As narrow as the arrow alone, but not before the bar is.
            let share = share(self.bar.get(), skyarch_ui::text_scale());
            let kept = fit(&widths, arrow, share.min(most));
            (width(&widths, &kept, arrow).min(most), most, -1, -1)
        }

        fn allocate(&self, root: &Widget, room: i32, height: i32, _: i32) {
            let Some((arrow, entries, widths)) = self.children(root) else {
                return;
            };
            let arrow_width = natural(&arrow);
            let shown = fit(&widths, arrow_width, room);
            let folds = shown.contains(&false);
            let mut both = entries.iter().zip(&shown);
            let changed = both.any(|(entry, shown)| entry.is_child_visible() != *shown);
            if let Some(heard) = self.heard.borrow().clone().filter(|_| changed) {
                // Nothing may change while it is laid out.
                glib::idle_add_local_once(move || heard());
            }
            // From the end, next to the clock.
            let mut at = room - width(&widths, &shown, arrow_width);
            let all = std::iter::once((&arrow, arrow_width, folds));
            let rest = entries.iter().zip(&widths).zip(&shown);
            let rest = rest.map(|((entry, (width, _)), shown)| (entry, *width, *shown));
            for (child, width, shown) in all.chain(rest) {
                child.set_child_visible(shown);
                if shown {
                    child.size_allocate(&Allocation::new(at, 0, width, height), -1);
                    at += width + GAP;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(ranks: &[Option<u8>]) -> Vec<(i32, Want)> {
        ranks.iter().map(|&rank| (28, Want { rank })).collect()
    }

    #[test]
    fn what_has_no_room_goes_behind_the_arrow() {
        // A pinned app, the network and the battery.
        let entries = all(&[Some(20), Some(60), Some(70)]);
        assert_eq!(fit(&entries, 30, 88), [true, true, true]);
        // Without the app there is an arrow, which takes as much: the network goes as well.
        assert_eq!(fit(&entries, 30, 87), [false, false, true]);
        assert_eq!(fit(&entries, 30, 90), [true, true, true]);
        assert_eq!(fit(&entries, 30, 59), [false, false, false]);
        assert_eq!(width(&entries, &[false; 3], 30), 30, "the arrow alone");
        assert_eq!(fit(&entries, 30, 0), [false, false, false]);
    }

    #[test]
    fn an_app_that_isnt_pinned_is_behind_it_however_wide_the_bar_is() {
        let entries = all(&[None, Some(20), Some(20), Some(60)]);
        assert_eq!(fit(&entries, 30, 1000), [false, true, true, true]);
        // Of two of the same rank the first stays.
        assert_eq!(fit(&entries, 30, 91), [false, true, false, true]);
        assert_eq!(fit(&[], 30, 1000), [false; 0]);
        assert_eq!(width(&[], &[], 30), 0);
    }

    #[test]
    fn a_narrow_bar_or_large_text_keeps_less() {
        assert_eq!(share(1280, 1.0), 168);
        assert_eq!(share(1000, 1.0), 0);
        assert_eq!(share(640, 1.0), 0);
        assert_eq!(share(1280, 1.5), 0);
        assert!(share(1728, 1.0) > 400);
    }
}
