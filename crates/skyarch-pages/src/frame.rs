//! What *Install skyarch*, *Set up skyarch* and the first start have in common: a window with the line of steps at
//! its top, the page under it, and Skip, Back and Next at the bottom right. A page that failed says so
//! over them, with a button to try again.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Label, Orientation, gdk, glib};
use skyarch_setup::flow::{Flow, Page};
use skyarch_ui::{self as ui, Size, Steps, Toasts, Tone, Variant};

/// As wide as a page gets: 580 for its text, and the 20 on each side that everything in the window
/// has (style.css, `.onboarding`).
const WIDTH: i32 = 580 + 2 * 20;

pub type Act = Rc<dyn Fn()>;

pub struct Frame {
    window: ApplicationWindow,
    root: gtk::Widget,
    steps: Steps,
    stack: gtk::Stack,
    /// Counts the pages shown: only the last one gets the keyboard.
    turn: Rc<Cell<u32>>,
    toasts: Toasts,
    problem: gtk::Box,
    problem_words: Label,
    again: gtk::Button,
    /// What *Try again* does now.
    trying: RefCell<Option<Act>>,
    back: gtk::Button,
    skip: gtk::Button,
    next: gtk::Button,
    /// What Next asked for is under way.
    busy: Cell<bool>,
    /// In place of the others while the installer can be stopped.
    cancel: gtk::Button,
    /// How it looks; None while it isn't there.
    cancels: Cell<Option<Variant>>,
    foot: gtk::Box,
}

impl Frame {
    /// In a window of its own.
    pub fn new(app: &Application, title: &str) -> Rc<Frame> {
        let window = ui::window(app, title, (720, 700));
        let frame = Frame::within(&window);
        window.set_child(Some(frame.root()));
        frame
    }

    /// For `window`, where [`root`](Self::root) is to be put.
    pub fn within(window: &ApplicationWindow) -> Rc<Frame> {
        let steps = Steps::new();
        steps.root().add_css_class("steps");
        let stack = ui::pages();

        let problem = gtk::Box::builder()
            .orientation(Orientation::Vertical)
            .accessible_role(gtk::AccessibleRole::Alert)
            .css_classes(["failure"])
            .visible(false)
            .build();
        let (notice, problem_words) = ui::notice_with_words(Tone::Bad);
        let again = ui::button("Try again", Variant::Outline);
        again.set_valign(Align::Center);
        notice.append(&again);
        problem.append(&notice);

        let back = ui::button_with_icon("lucide-arrow-left-symbolic", "Back", Variant::Outline);
        let skip = ui::button("Skip", Variant::Outline);
        let next = ui::button("Next", Variant::Solid);
        let cancel = ui::button("Cancel", Variant::Outline);
        cancel.set_visible(false);
        // Back and Next stay where they are, whether a page can be skipped or not.
        let ways = ui::actions();
        for way in [&skip, &back, &next, &cancel] {
            ways.append(way);
        }
        // From side to side of the window, not of the page: its buttons are the window's.
        let foot = gtk::Box::new(Orientation::Vertical, 0);
        foot.add_css_class("foot");
        foot.append(&ways);

        let body = gtk::Box::new(Orientation::Vertical, 0);
        body.add_css_class("onboarding");
        body.append(&ui::at_most(WIDTH, steps.root()));
        body.append(&stack);
        body.append(&ui::at_most(WIDTH, &problem));
        body.append(&foot);
        let toasts = Toasts::new(&body);
        // Enter in a field goes on, where Next can be pressed.
        window.set_default_widget(Some(&next));

        let frame = Rc::new(Frame {
            window: window.clone(),
            root: toasts.root().clone().upcast(),
            steps,
            stack,
            turn: Rc::default(),
            toasts,
            problem,
            problem_words,
            again,
            trying: RefCell::default(),
            back,
            skip,
            next,
            busy: Cell::default(),
            cancel,
            cancels: Cell::default(),
            foot,
        });
        let this = Rc::downgrade(&frame);
        frame.again.connect_clicked(move |_| {
            let Some(this) = this.upgrade() else { return };
            let act = this.trying.borrow().clone();
            this.fail(None);
            if let Some(act) = act {
                act();
            }
        });
        // Alt + Left goes back, as in a browser.
        let keys = gtk::EventControllerKey::new();
        let back = frame.back.downgrade();
        keys.connect_key_pressed(move |_, key, _, held| {
            if key == gdk::Key::Left
                && held.contains(gdk::ModifierType::ALT_MASK)
                && let Some(back) = back.upgrade()
                && back.is_visible()
                && back.is_sensitive()
            {
                back.emit_clicked();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        frame.window.add_controller(keys);
        frame
    }

    pub fn window(&self) -> &ApplicationWindow {
        &self.window
    }

    pub fn root(&self) -> &gtk::Widget {
        &self.root
    }

    pub fn toasts(&self) -> &Toasts {
        &self.toasts
    }

    /// Adds a page: a [`page`] of words and controls, which scrolls.
    pub fn add(&self, page: impl Page, content: &gtk::Box) {
        content.add_css_class("page");
        let content = ui::at_most(WIDTH, content);
        content.set_valign(Align::Start);
        self.stack
            .add_named(&ui::scrolled(&content), Some(page.id()));
    }

    pub fn connect_back(&self, act: impl Fn() + 'static) {
        self.back.connect_clicked(move |_| act());
    }

    pub fn connect_skip(&self, act: impl Fn() + 'static) {
        self.skip.connect_clicked(move |_| act());
    }

    pub fn connect_next(&self, act: impl Fn() + 'static) {
        self.next.connect_clicked(move |_| act());
    }

    /// Shows where the person is; `done` says which pages are.
    pub fn show<P: Page>(&self, flow: &Flow<P>, done: impl Fn(P) -> bool) {
        let steps: Vec<(&str, bool)> = flow.pages().iter().map(|p| (p.title(), done(*p))).collect();
        self.steps.show(&steps, flow.number() - 1);
        self.back.set_visible(flow.can_go_back());
        let page = flow.page().id();
        if self.stack.visible_child_name().as_deref() == Some(page) {
            return;
        }
        self.fail(None);
        if let Some(page) = self.stack.child_by_name(page) {
            follow_focus(&page, false);
        }
        self.stack.set_visible_child_name(page);
        self.turn.set(self.turn.get().wrapping_add(1));
        let (turn, mine) = (self.turn.clone(), self.turn.get());
        let (window, stack) = (self.window.downgrade(), self.stack.downgrade());
        let cancel = self.cancel.downgrade();
        glib::idle_add_local_once(move || {
            if turn.get() == mine
                && let (Some(window), Some(stack)) = (window.upgrade(), stack.upgrade())
                && let Some(page) = stack.visible_child()
            {
                begin(&window, &page);
                // What can be stopped has nothing else to do on it.
                if let Some(cancel) = cancel.upgrade()
                    && cancel.is_visible()
                {
                    cancel.grab_focus();
                }
            }
        });
    }

    /// What Next says, and whether it can be pressed.
    pub fn set_next(&self, words: &str, ready: bool) {
        set_words(&self.next, words);
        self.next.set_sensitive(ready && !self.busy.get());
    }

    pub fn focus_next(&self) {
        self.next.grab_focus();
    }

    /// Next has something erased, and looks it.
    pub fn set_destructive(&self, destroys: bool) {
        let variant = if destroys {
            Variant::Destructive
        } else {
            Variant::Solid
        };
        ui::dress(&self.next, variant, Size::Medium);
    }

    /// What Next asked for is under way, and nothing on the page can be pressed or changed meanwhile;
    /// [`set_next`](Self::set_next) says when Next can be pressed again.
    pub fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        ui::set_busy(&self.next, busy);
        self.stack.set_sensitive(!busy);
        self.back.set_sensitive(!busy);
    }

    pub fn connect_cancel(&self, act: impl Fn(&gtk::Button) + 'static) {
        self.cancel.connect_clicked(act);
    }

    /// *Cancel* alone at the bottom, where it is always in view, looking like this; None for the
    /// buttons there are otherwise.
    pub fn set_cancel(&self, cancels: Option<Variant>) {
        self.next.set_visible(cancels.is_none());
        if cancels.is_some() {
            self.back.set_visible(false);
            self.skip.set_visible(false);
        }
        if self.cancels.replace(cancels) == cancels {
            return;
        }
        self.cancel.set_visible(cancels.is_some());
        if let Some(variant) = cancels {
            ui::dress(&self.cancel, variant, Size::Medium);
            self.cancel.grab_focus();
        }
    }

    /// There is no way back from this page.
    pub fn hide_back(&self) {
        self.back.set_visible(false);
    }

    /// Whether the page can be left with the buttons at the bottom.
    pub fn show_foot(&self, shown: bool) {
        self.foot.set_visible(shown);
    }

    /// What Skip says; without words there is none.
    pub fn set_skip(&self, words: Option<&str>) {
        self.skip.set_visible(words.is_some());
        if let Some(words) = words {
            set_words(&self.skip, words);
        }
    }

    /// Says what failed on this page, and what *Try again* does if it is worth it, or that nothing
    /// did.
    pub fn fail(&self, failed: Option<(&str, Option<Act>)>) {
        self.problem.set_visible(failed.is_some());
        let (words, act) = match failed {
            Some((words, act)) => (words, act),
            None => ("", None),
        };
        self.problem_words.set_text(words);
        self.problem.update_property(&[Property::Label(words)]);
        self.again.set_visible(act.is_some());
        *self.trying.borrow_mut() = act;
    }
}

/// The keyboard goes on at the first control of `page`, and the page is seen from its top, also
/// where that control is further down.
fn begin(window: &ApplicationWindow, page: &gtk::Widget) {
    // Parts of it may have come since.
    follow_focus(page, false);
    // From one that has it already, it would go to the next.
    let before = GtkWindowExt::focus(window);
    GtkWindowExt::set_focus(window, None::<&gtk::Widget>);
    if !page.child_focus(gtk::DirectionType::TabForward)
        && let Some(before) = before
    {
        before.grab_focus();
    }
    for scroller in scrollers(page) {
        scroller.vadjustment().set_value(0.0);
    }
    follow_focus(page, true);
}

/// Whether `page` scrolls to the control that gets the keyboard.
fn follow_focus(page: &gtk::Widget, follows: bool) {
    for scroller in scrollers(page) {
        if let Some(view) = scroller.child().and_downcast::<gtk::Viewport>() {
            view.set_scroll_to_focus(follows);
        }
    }
}

/// What scrolls in `page`, but not what scrolls within that.
fn scrollers(page: &gtk::Widget) -> Vec<gtk::ScrolledWindow> {
    if let Some(scroller) = page.downcast_ref::<gtk::ScrolledWindow>() {
        return vec![scroller.clone()];
    }
    let mut found = Vec::new();
    let mut child = page.first_child();
    while let Some(part) = child {
        found.extend(scrollers(&part));
        child = part.next_sibling();
    }
    found
}

fn set_words(button: &gtk::Button, words: &str) {
    let label = button
        .child()
        .and_then(|content| content.last_child())
        .and_downcast::<Label>();
    if let Some(label) = label {
        label.set_text(words);
    }
}

/// A page: its title, a line or two about it, and room for what it holds.
pub fn page(title: &str, about: &str) -> gtk::Box {
    let page = ui::column();
    page.append(&ui::page_title(title));
    if !about.is_empty() {
        page.append(&ui::muted(about));
    }
    page
}

/// Keys to press together, as caps.
pub fn keys(names: &[&str]) -> gtk::Box {
    let line = gtk::Box::new(Orientation::Horizontal, 6);
    line.add_css_class("keys");
    line.set_halign(Align::Start);
    for (at, name) in names.iter().enumerate() {
        if at > 0 {
            line.append(&ui::detail("+"));
        }
        line.append(&ui::key(name));
    }
    line
}

#[cfg(test)]
mod tests {
    use skyarch_setup::first::SetupPage;
    use skyarch_ui::picture::wait;

    use super::*;

    /// At the right edge of the window, however wide that is, Next outermost and Back beside it; and
    /// they stay there when the page can't be skipped. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn the_buttons_stand_at_the_right_edge_of_the_footer() {
        gtk::init().expect("a display");
        let _theme = ui::Theme::install(crate::STYLE);
        let app = Application::new(None::<&str>, gtk::gio::ApplicationFlags::NON_UNIQUE);
        app.register(gtk::gio::Cancellable::NONE).expect("an app");
        for width in [500, 720, 1100] {
            let frame = Frame::new(&app, "Set up skyarch");
            frame.add(SetupPage::ALL[0], &gtk::Box::new(Orientation::Vertical, 0));
            frame.window.set_default_size(width, 700);
            frame.window.present();
            frame.set_skip(Some("Skip"));
            wait(400);
            // From the footer's right edge, as the desktop may give the window another width meanwhile. A
            // widget's width leaves out its padding, which keeps them off the window's edge.
            let span = |button: &gtk::Button| {
                let bounds = button.compute_bounds(&frame.foot).expect("laid out");
                let end = frame.foot.width() as f32 - bounds.x();
                (end, end - bounds.width())
            };
            let (back, next) = (span(&frame.back), span(&frame.next));
            assert_eq!(next.1, 0.0, "{width} wide");
            assert_eq!(back.1, next.0 + 8.0);
            assert_eq!(span(&frame.skip).1, back.0 + 8.0);
            frame.set_skip(None);
            wait(200);
            assert_eq!((span(&frame.back), span(&frame.next)), (back, next));
            frame.set_cancel(Some(Variant::Outline));
            wait(200);
            assert_eq!(span(&frame.cancel).1, next.1);
            frame.window.destroy();
        }
    }
}
