//! Tabs: a segmented bar of toggle buttons, as in shadcn's Tabs, that switches a
//! `gtk::Stack`'s pages. GTK's own `StackSwitcher` shows a page's icon or its name, not both.
//! Where there isn't room for every name, the tabs behind are their icons, with a tooltip, and where there isn't
//! room for those either, the bar scrolls, the tab in front in view. A quieter bar has its icons only then, and
//! doesn't scroll.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::accessible::{Property, Relation, State};
use gtk::prelude::*;
use gtk::{AccessibleRole, Align, Label, Orientation, gdk, glib};

/// A bar of tabs and the stack they switch.
pub struct Tabs {
    root: gtk::Box,
    /// What the bar scrolls in, so that its window can be narrower than all of its tabs.
    strip: Option<gtk::ScrolledWindow>,
    stack: gtk::Stack,
    tabs: RefCell<Vec<Tab>>,
    /// The width all the names take, as last measured with them all shown, and the text size then.
    full: Cell<i32>,
    text: Cell<f64>,
    /// Only the tab in front has its name.
    compact: Cell<bool>,
    /// The icons are there only where the names aren't.
    quiet: bool,
}

impl std::fmt::Debug for Tabs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tabs")
            .field("stack", &self.stack)
            .finish_non_exhaustive()
    }
}

struct Tab {
    name: String,
    title: String,
    button: gtk::ToggleButton,
    label: Label,
    icon: Option<gtk::Image>,
}

impl Tabs {
    /// The bar of `stack`'s pages, named `spoken`. Keep it for as long as the stack: it follows the
    /// page in front.
    pub fn new(stack: &gtk::Stack, spoken: &str) -> Rc<Tabs> {
        Tabs::made(stack, spoken, false)
    }

    /// A quieter bar, for tabs on a page that has tabs over it already: its icons show only where
    /// there isn't room for the names.
    pub fn quiet(stack: &gtk::Stack, spoken: &str) -> Rc<Tabs> {
        Tabs::made(stack, spoken, true)
    }

    fn made(stack: &gtk::Stack, spoken: &str, quiet: bool) -> Rc<Tabs> {
        let classes: &[&str] = if quiet {
            &["ui-tabs", "quiet"]
        } else {
            &["ui-tabs"]
        };
        let root = gtk::Box::builder()
            .orientation(Orientation::Horizontal)
            .accessible_role(AccessibleRole::TabList)
            .halign(Align::Center)
            .valign(Align::Center)
            .css_classes(classes)
            .build();
        root.update_property(&[Property::Label(spoken)]);
        let strip = (!quiet).then(|| {
            gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::External)
                .vscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_width(true)
                .halign(Align::Center)
                .valign(Align::Center)
                .child(&root)
                .build()
        });
        let tabs = Rc::new(Tabs {
            root,
            strip,
            stack: stack.clone(),
            tabs: RefCell::default(),
            full: Cell::new(0),
            text: Cell::new(1.0),
            compact: Cell::new(false),
            quiet,
        });
        let this = Rc::downgrade(&tabs);
        stack.connect_visible_child_name_notify(move |_| {
            if let Some(this) = this.upgrade() {
                this.show_front();
                in_view_soon(&Rc::downgrade(&this));
            }
        });
        // The room it has changed, or what is in it.
        if let Some(strip) = &tabs.strip {
            let this = Rc::downgrade(&tabs);
            strip
                .hadjustment()
                .connect_changed(move |_| in_view_soon(&this));
        }
        // The arrows, Home and End go through the tabs, opening each.
        let keys = gtk::EventControllerKey::new();
        let this = Rc::downgrade(&tabs);
        keys.connect_key_pressed(move |_, key, _, _| {
            match this.upgrade().is_some_and(|this| this.go(key)) {
                true => glib::Propagation::Stop,
                false => glib::Propagation::Proceed,
            }
        });
        tabs.root.add_controller(keys);
        // Fitted again whenever the window's size changes.
        let this = Rc::downgrade(&tabs);
        tabs.root.connect_realize(move |root| {
            let Some(surface) = root.native().and_then(|native| native.surface()) else {
                return;
            };
            let this = this.clone();
            surface.connect_layout(move |_, _, _| fit_soon(&this));
        });
        tabs
    }

    pub fn root(&self) -> &gtk::Widget {
        match &self.strip {
            Some(strip) => strip.upcast_ref(),
            None => self.root.upcast_ref(),
        }
    }

    /// Adds `child` to the stack as page `name`, and its tab at the end of the bar.
    pub fn add(
        self: &Rc<Self>,
        name: &str,
        title: &str,
        icon: Option<&str>,
        child: &impl IsA<gtk::Widget>,
    ) {
        let page = self.stack.add_titled(child, Some(name), title);
        let content = gtk::Box::new(Orientation::Horizontal, 8);
        content.set_halign(Align::Center);
        let icon = icon.map(crate::icon);
        if let Some(icon) = &icon {
            icon.set_pixel_size(20);
            content.append(icon);
        }
        let label = Label::new(Some(title));
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        content.append(&label);
        let button = gtk::ToggleButton::builder()
            .accessible_role(AccessibleRole::Tab)
            .child(&content)
            .build();
        button.update_property(&[Property::Label(title)]);
        button.update_relation(&[Relation::Controls(&[page.upcast_ref()])]);
        if let Some(first) = self.tabs.borrow().first() {
            button.set_group(Some(&first.button));
        }
        let (stack, shown) = (self.stack.downgrade(), name.to_owned());
        button.connect_toggled(move |button| {
            if button.is_active()
                && let Some(stack) = stack.upgrade()
            {
                stack.set_visible_child_name(&shown);
            }
        });
        self.root.append(&button);
        self.tabs.borrow_mut().push(Tab {
            name: name.to_owned(),
            title: title.to_owned(),
            button,
            label,
            icon,
        });
        // Measured again with the new name among them.
        self.compact.set(false);
        self.show_front();
        fit_soon(&Rc::downgrade(self));
    }

    /// Marks the page in front, and shows the names there is room for.
    fn show_front(&self) {
        let front = self.stack.visible_child_name();
        for tab in self.tabs.borrow().iter() {
            let active = front.as_deref() == Some(tab.name.as_str());
            tab.button.set_active(active);
            tab.button.update_state(&[State::Selected(Some(active))]);
            // One stop for the Tab key: the arrows go on from there.
            tab.button.set_focusable(active);
            let named = active || tab.icon.is_none() || !self.compact.get();
            if let Some(icon) = &tab.icon {
                icon.set_visible(!self.quiet || self.compact.get());
            }
            tab.label.set_visible(named);
            tab.button
                .set_tooltip_text((!named).then_some(tab.title.as_str()));
        }
    }

    fn go(&self, key: gdk::Key) -> bool {
        let front = self.stack.visible_child_name();
        let tabs = self.tabs.borrow();
        let at = tabs
            .iter()
            .position(|tab| front.as_deref() == Some(tab.name.as_str()));
        let Some(to) = at.and_then(|at| step(key, at, tabs.len())) else {
            return false;
        };
        let (name, button) = (tabs[to].name.clone(), tabs[to].button.clone());
        drop(tabs);
        self.stack.set_visible_child_name(&name);
        button.grab_focus();
        true
    }

    fn fit(&self) {
        // In a header bar, what its buttons leave.
        let Some(parent) = self.root().parent() else {
            return;
        };
        let beside = parent.downcast_ref::<gtk::CenterBox>().map_or(0, |bar| {
            [bar.start_widget(), bar.end_widget()]
                .iter()
                .flatten()
                .map(|widget| widget.measure(Orientation::Horizontal, -1).1)
                .sum()
        });
        let text = crate::text_scale();
        if self.text.replace(text) != text && self.compact.replace(false) {
            self.show_front();
        }
        if !self.compact.get() {
            self.full
                .set(self.root.measure(Orientation::Horizontal, -1).1);
        }
        let compact = parent.width() > 0 && parent.width() - beside < self.full.get();
        if self.compact.replace(compact) != compact {
            self.show_front();
        }
    }

    /// Scrolls the tab in front into view.
    fn show_in_view(&self) {
        let front = self.stack.visible_child_name();
        let tabs = self.tabs.borrow();
        let front = tabs
            .iter()
            .find(|tab| front.as_deref() == Some(tab.name.as_str()));
        if let Some((strip, tab)) = self.strip.as_ref().zip(front)
            && let Some(at) = tab.button.compute_bounds(&self.root)
        {
            let (from, to) = (f64::from(at.x()), f64::from(at.x() + at.width()));
            strip.hadjustment().clamp_page(from, to);
        }
    }
}

/// Has the tab in front in view, once what changed is laid out.
fn in_view_soon(tabs: &std::rc::Weak<Tabs>) {
    let tabs = tabs.clone();
    glib::idle_add_local_once(move || {
        if let Some(tabs) = tabs.upgrade() {
            tabs.show_in_view();
        }
    });
}

/// Fits the names once the window has laid itself out.
fn fit_soon(tabs: &std::rc::Weak<Tabs>) {
    let tabs = tabs.clone();
    glib::idle_add_local_once(move || {
        if let Some(tabs) = tabs.upgrade() {
            tabs.fit();
        }
    });
}

/// Where `key` goes from tab `at` of `count`: around at the ends; None for another key.
pub(crate) fn step(key: gdk::Key, at: usize, count: usize) -> Option<usize> {
    match key {
        gdk::Key::Left | gdk::Key::KP_Left | gdk::Key::Up | gdk::Key::KP_Up => {
            Some((at + count - 1) % count)
        }
        gdk::Key::Right | gdk::Key::KP_Right | gdk::Key::Down | gdk::Key::KP_Down => {
            Some((at + 1) % count)
        }
        gdk::Key::Home => Some(0),
        gdk::Key::End => Some(count - 1),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrows_go_around() {
        assert_eq!(step(gdk::Key::Right, 0, 3), Some(1));
        assert_eq!(step(gdk::Key::Right, 2, 3), Some(0));
        assert_eq!(step(gdk::Key::Left, 0, 3), Some(2));
        assert_eq!(step(gdk::Key::End, 0, 3), Some(2));
        assert_eq!(step(gdk::Key::Home, 2, 3), Some(0));
        assert_eq!(step(gdk::Key::a, 0, 3), None);
    }

    /// Needs a display, as `everything_fits_a_narrow_window` does.
    #[test]
    #[ignore = "needs a display"]
    fn an_icon_alone_has_its_name_as_a_tooltip() {
        gtk::init().expect("a display");
        let stack = gtk::Stack::new();
        let tabs = Tabs::new(&stack, "Agents");
        for (name, title) in [("one", "Claude Code"), ("two", "Codex")] {
            let page = gtk::Box::new(Orientation::Vertical, 0);
            tabs.add(name, title, Some("lucide-x-symbolic"), &page);
        }
        let tooltips = || -> Vec<Option<String>> {
            let tabs = tabs.tabs.borrow();
            let tooltip = |tab: &Tab| tab.button.tooltip_text().map(Into::into);
            tabs.iter().map(tooltip).collect()
        };
        assert_eq!(tooltips(), [None, None], "all have their names");
        tabs.compact.set(true);
        tabs.show_front();
        assert_eq!(tooltips(), [None, Some("Codex".to_owned())]);
        stack.set_visible_child_name("two");
        assert_eq!(tooltips(), [Some("Claude Code".to_owned()), None]);
    }

    /// Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn a_bar_with_more_tabs_than_room_scrolls_to_the_one_in_front() {
        gtk::init().expect("a display");
        let stack = gtk::Stack::new();
        let tabs = Tabs::new(&stack, "Agents");
        let names = ["skyarch", "Claude Code", "Codex", "Pi", "OpenCode", "More"];
        for title in names {
            let page = gtk::Box::new(Orientation::Vertical, 0);
            tabs.add(title, title, Some("lucide-x-symbolic"), &page);
        }
        let place = gtk::Box::new(Orientation::Horizontal, 0);
        place.append(tabs.root());
        let lay_out = || {
            place.measure(Orientation::Horizontal, -1);
            let height = place.measure(Orientation::Vertical, 100).1;
            place.allocate(100, height, -1, None);
        };
        let least = place.measure(Orientation::Horizontal, -1).0;
        assert!(least <= 100, "{least}");
        lay_out();
        tabs.fit();
        assert!(tabs.compact.get());
        for name in ["More", "skyarch", "Pi"] {
            stack.set_visible_child_name(name);
            lay_out();
            tabs.show_in_view();
            let at = names.iter().position(|n| *n == name).expect("a tab");
            let bounds = tabs.tabs.borrow()[at].button.compute_bounds(&tabs.root);
            let bounds = bounds.expect("a place");
            let scroll = tabs.strip.as_ref().expect("it scrolls").hadjustment();
            let (from, to) = (scroll.value(), scroll.value() + scroll.page_size());
            let (left, right) = (
                f64::from(bounds.x()),
                f64::from(bounds.x() + bounds.width()),
            );
            assert!(
                left >= from - 1.0 && left < to && (right <= to + 1.0 || right - left > to - from),
                "{name}: {left} to {right} in {from} to {to}"
            );
        }
    }

    /// Needs a display. `GALLERY_TEXT=150` has it with larger text.
    #[test]
    #[ignore = "needs a display"]
    fn a_quiet_bar_without_room_for_its_names_has_icons() {
        gtk::init().expect("a display");
        crate::picture::set_text_size();
        let stack = gtk::Stack::new();
        let tabs = Tabs::quiet(&stack, "Models");
        for title in ["Suggested", "Installed", "Download", "Servers"] {
            let page = gtk::Box::new(Orientation::Vertical, 0);
            tabs.add(title, title, Some("lucide-x-symbolic"), &page);
        }
        let icons = || {
            let tabs = tabs.tabs.borrow();
            let shown = |tab: &Tab| tab.icon.as_ref().is_some_and(|icon| icon.get_visible());
            tabs.iter().filter(|tab| shown(tab)).count()
        };
        assert_eq!(icons(), 0, "its names say enough");
        let place = gtk::Box::new(Orientation::Vertical, 0);
        place.append(tabs.root());
        let full = tabs.root.measure(Orientation::Horizontal, -1).1;
        for (width, compact) in [(full + 10, false), (full - 10, true)] {
            place.measure(Orientation::Horizontal, -1);
            let height = place.measure(Orientation::Vertical, width).1;
            place.allocate(width, height, -1, None);
            tabs.fit();
            assert_eq!(tabs.compact.get(), compact);
            assert_eq!(icons(), if compact { 4 } else { 0 });
        }
        let least = tabs.root.measure(Orientation::Horizontal, -1).1;
        assert!(least < full, "{least} of {full}");
    }
}
