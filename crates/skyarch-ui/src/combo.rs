//! A list to choose one from with a search over it (shadcn's Combobox). It looks as GTK's drop-down
//! does and has its CSS names, but that one's search leaves the list where it was scrolled to, in
//! its own order, and does nothing at Enter.

use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::ObjectSubclassIsExt;

use crate::find;
use crate::select::{CHOOSE, More, once_laid_out};

glib::wrapper! {
    /// Shows what is chosen; pressed, it opens a search over all there is. What Enter takes is
    /// marked: the best one found, or what the arrow keys went to. The mark isn't GTK's selection,
    /// which goes to any row that the pointer is over, also when the rows move and not the pointer.
    pub struct Combo(ObjectSubclass<imp::Combo>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Combo {
    /// An empty one, named `spoken`.
    pub fn new(spoken: &str) -> Combo {
        let combo: Combo = glib::Object::new();
        crate::speak(&combo, spoken);
        let imp = combo.imp();
        // What the keyboard goes to are its parts, and each is named by itself.
        crate::speak(&imp.popover, spoken);
        crate::speak(&imp.list, spoken);
        crate::speak(&imp.search, &format!("{spoken}, search"));
        imp.spoken.replace(spoken.to_owned());
        combo.show_chosen();
        combo
    }

    /// The choices: each one's ID and words. The one chosen stays, if it's still among them. An
    /// open list isn't disturbed by the same choices again.
    pub fn set_choices(&self, choices: Vec<(String, String)>) {
        let imp = self.imp();
        if *imp.choices.borrow() == choices {
            return;
        }
        let chosen = self.chosen();
        imp.choices.replace(choices);
        self.choose(chosen.as_deref());
        if imp.popover.is_visible() {
            self.fill();
        }
    }

    /// Shows this one as chosen, or none; [`connect_chosen`](Self::connect_chosen) isn't told.
    pub fn choose(&self, id: Option<&str>) {
        let choices = self.imp().choices.borrow();
        let at = id.and_then(|id| choices.iter().position(|(one, _)| one == id));
        drop(choices);
        let imp = self.imp();
        let before = imp.chosen.replace(at);
        self.show_chosen();
        if imp.popover.is_visible() && before != at {
            let marked = {
                let found = imp.found.borrow();
                let listed = |at: Option<usize>| found.iter().position(|one| Some(*one) == at);
                let typed = imp.search.text();
                find::follow(imp.marked.get(), &typed, listed(before), listed(at))
            };
            self.mark(marked);
        }
    }

    pub fn chosen(&self) -> Option<String> {
        let (at, choices) = (self.imp().chosen.get()?, self.imp().choices.borrow());
        choices.get(at).map(|(id, _)| id.clone())
    }

    /// Calls `heard` with the ID the person chooses.
    pub fn connect_chosen(&self, heard: impl Fn(&str) + 'static) {
        self.imp().heard.replace(Some(Rc::new(heard)));
    }

    /// A button under the list, whatever is searched: `more`'s words, and what it does.
    pub(crate) fn set_more(&self, (words, run): More) {
        let imp = self.imp();
        if let Some(label) = imp.more.child().and_downcast::<gtk::Label>() {
            label.set_text(&words);
        }
        imp.more.set_visible(true);
        imp.run.replace(Some(run));
    }

    fn show_chosen(&self) {
        let imp = self.imp();
        let choices = imp.choices.borrow();
        let chosen = imp.chosen.get().and_then(|at| choices.get(at));
        let words = chosen.map_or("", |(_, words)| words);
        imp.words
            .set_text(if chosen.is_some() { words } else { CHOOSE });
        self.update_property(&[gtk::accessible::Property::ValueText(words)]);
        let shown = imp.words.text();
        crate::speak(&imp.button, &format!("{}, {shown}", imp.spoken.borrow()));
    }

    /// Lists what is found by what is typed.
    fn fill(&self) {
        let imp = self.imp();
        let choices = imp.choices.borrow().clone();
        let words: Vec<_> = choices.iter().map(|(_, words)| apart(words)).collect();
        let words = words.iter().map(|words| words.as_str());
        let found = find::find(&apart(&imp.search.text()), words, imp.chosen.get());
        let listed: Vec<&str> = found.at.iter().map(|at| &*choices[*at].1).collect();
        imp.nothing.set_visible(listed.is_empty());
        // Before the list: its rows ask which one is chosen, and which is marked.
        imp.found.replace(found.at.clone());
        imp.marked.set(found.marked);
        imp.model.splice(0, imp.model.n_items(), &listed);
        self.mark(found.marked);
    }

    /// Marks one that is listed as what Enter takes, and scrolls to it.
    fn mark(&self, at: Option<usize>) {
        self.imp().marked.set(at);
        for (at, row) in self.imp().rows.borrow().iter() {
            self.dress(*at, row);
        }
        self.scroll();
    }

    /// Shows at `row`, the one listed at `at`, whether it is marked and whether it is chosen.
    fn dress(&self, at: u32, row: &gtk::Box) {
        let imp = self.imp();
        let at = at as usize;
        if imp.marked.get() == Some(at) {
            row.add_css_class("marked");
        } else {
            row.remove_css_class("marked");
        }
        let one = imp.found.borrow().get(at).copied();
        if let Some(check) = row.last_child() {
            let chosen = one.is_some() && one == imp.chosen.get();
            check.set_opacity(if chosen { 1.0 } else { 0.0 });
        }
    }

    fn scroll(&self) {
        if let Some(at) = self.imp().marked.get() {
            let list = &self.imp().list;
            list.scroll_to(at as u32, gtk::ListScrollFlags::NONE, None);
        }
    }

    fn open(&self) {
        let imp = self.imp();
        imp.search.set_text("");
        self.fill();
        imp.popover.popup();
        imp.search.grab_focus();
        // Its mark can only be scrolled to once it was laid out.
        let this = self.downgrade();
        once_laid_out(&imp.popover, move || {
            if let Some(this) = this.upgrade() {
                this.scroll();
            }
        });
    }

    #[cfg(test)]
    pub(crate) fn pick_more(&self) {
        self.imp().more.emit_clicked();
    }

    fn close(&self) {
        self.imp().popover.popdown();
        self.imp().button.grab_focus();
    }

    /// The person takes this one of those listed.
    fn take(&self, at: Option<usize>) {
        let imp = self.imp();
        let at = at.and_then(|at| imp.found.borrow().get(at).copied());
        let Some(at) = at else { return };
        self.close();
        if imp.chosen.replace(Some(at)) == Some(at) {
            return;
        }
        self.show_chosen();
        // Not held while it's called: it may well set the choices again.
        let heard = imp.heard.borrow().clone();
        if let (Some(id), Some(heard)) = (self.chosen(), heard) {
            heard(&id);
        }
    }

    fn build(&self) {
        let imp = self.imp();
        self.add_css_class("ui-select");
        self.add_css_class("with-search");
        imp.words.set_xalign(0.0);
        imp.words.set_hexpand(true);
        imp.words.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let arrow: gtk::Image = glib::Object::builder()
            .property("css-name", "arrow")
            .property("icon-name", "pan-down-symbolic")
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .build();
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        line.append(&imp.words);
        line.append(&arrow);
        imp.button.set_child(Some(&line));
        imp.button.set_parent(self);

        imp.search.set_placeholder_text(Some("Search…"));
        imp.search.set_hexpand(true);
        imp.search.set_width_chars(6);
        imp.search.set_max_width_chars(6);
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        bar.add_css_class("dropdown-searchbar");
        bar.append(&imp.search);
        imp.nothing.set_text("Nothing found");
        imp.nothing.add_css_class("ui-muted");
        imp.nothing.add_css_class("nothing-found");
        imp.nothing.set_xalign(0.0);
        let unselected = gtk::NoSelection::new(Some(imp.model.clone()));
        imp.list.set_model(Some(&unselected));
        imp.list.set_factory(Some(&self.rows()));
        imp.list.set_single_click_activate(true);
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .max_content_height(400)
            .propagate_natural_height(true)
            .child(&imp.list)
            .build();
        // Neither it nor a row takes the focus, by pointer or key: letters always go to the search.
        scrolled.set_can_focus(false);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&bar);
        content.append(&imp.nothing);
        content.append(&scrolled);
        let words = gtk::Label::new(None);
        words.set_xalign(0.0);
        imp.more.set_child(Some(&words));
        imp.more.add_css_class("more");
        imp.more.set_visible(false);
        content.append(&imp.more);
        imp.popover.set_child(Some(&content));
        imp.popover.set_has_arrow(false);
        imp.popover.set_halign(gtk::Align::Start);
        imp.popover.add_css_class("menu");
        imp.popover.set_parent(self);
        self.connect();
    }

    /// Its rows: the words, with a check at the one chosen. It knows those that are in use.
    fn rows(&self) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                let words = gtk::Label::new(None);
                words.set_xalign(0.0);
                words.set_hexpand(true);
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                row.add_css_class("choice");
                row.append(&words);
                row.append(&crate::icon("lucide-check-symbolic"));
                item.set_child(Some(&row));
                item.set_selectable(false);
            }
        });
        let this = self.downgrade();
        factory.connect_bind(move |_, item| {
            if let (Some(this), Some(item)) = (this.upgrade(), item.downcast_ref::<gtk::ListItem>())
                && let Some(row) = item.child().and_downcast::<gtk::Box>()
                && let Some(words) = row.first_child().and_downcast::<gtk::Label>()
                && let Some(one) = item.item().and_downcast::<gtk::StringObject>()
            {
                words.set_text(&one.string());
                this.dress(item.position(), &row);
                this.imp().rows.borrow_mut().push((item.position(), row));
            }
        });
        let this = self.downgrade();
        factory.connect_unbind(move |_, item| {
            if let (Some(this), Some(item)) = (this.upgrade(), item.downcast_ref::<gtk::ListItem>())
                && let Some(row) = item.child()
            {
                let mut rows = this.imp().rows.borrow_mut();
                rows.retain(|(_, one)| *one.upcast_ref::<gtk::Widget>() != row);
            }
        });
        factory
    }

    fn connect(&self) {
        let imp = self.imp();
        let this = self.downgrade();
        imp.button.connect_toggled(move |button| {
            let Some(this) = this.upgrade() else { return };
            let open = button.is_active();
            if open {
                this.open();
            } else {
                this.imp().popover.popdown();
            }
            this.update_state(&[gtk::accessible::State::Expanded(Some(open))]);
        });
        let button = imp.button.downgrade();
        imp.popover.connect_closed(move |_| {
            if let Some(button) = button.upgrade() {
                button.set_active(false);
            }
        });
        // Not its `search-changed`, which waits a moment: Enter may come before that.
        let this = self.downgrade();
        imp.search.connect_changed(move |_| {
            if let Some(this) = this
                .upgrade()
                .filter(|this| this.imp().popover.is_visible())
            {
                this.fill();
            }
        });
        let this = self.downgrade();
        imp.search.connect_activate(move |_| {
            if let Some(this) = this.upgrade() {
                this.take(this.imp().marked.get());
            }
        });
        // Escape: what was typed first, then the list.
        let this = self.downgrade();
        imp.search.connect_stop_search(move |search| {
            if let Some(this) = this.upgrade() {
                match search.text().is_empty() {
                    true => this.close(),
                    false => search.set_text(""),
                }
            }
        });
        let this = self.downgrade();
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, _| {
            use gtk::gdk::Key;
            let down = match key {
                Key::Down | Key::KP_Down => true,
                Key::Up | Key::KP_Up => false,
                _ => return glib::Propagation::Proceed,
            };
            if let Some(this) = this.upgrade() {
                let count = this.imp().found.borrow().len();
                this.mark(find::next(this.imp().marked.get(), count, down));
            }
            glib::Propagation::Stop
        });
        imp.search.add_controller(keys);
        let this = self.downgrade();
        imp.more.connect_clicked(move |_| {
            let Some(this) = this.upgrade() else { return };
            this.close();
            // Not held while it's called, as in `take`.
            let run = this.imp().run.borrow().clone();
            if let Some(run) = run {
                run();
            }
        });
        let this = self.downgrade();
        imp.list.connect_activate(move |_, at| {
            if let Some(this) = this.upgrade() {
                this.take(Some(at as usize));
            }
        });
    }
}

/// With its accents apart, for [`find`].
fn apart(text: &str) -> glib::GString {
    glib::normalize(text, glib::NormalizeMode::All)
}

mod imp {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use gtk::subclass::prelude::*;
    use gtk::{Allocation, DirectionType, Orientation, SizeRequestMode, glib, prelude::*};

    use crate::select::Heard;

    pub struct Combo {
        /// What it is called, for who can't see it.
        pub spoken: RefCell<String>,
        pub button: gtk::ToggleButton,
        pub words: gtk::Label,
        pub popover: gtk::Popover,
        pub search: gtk::SearchEntry,
        pub nothing: gtk::Label,
        pub list: gtk::ListView,
        pub model: gtk::StringList,
        /// Each one's ID and words.
        pub choices: RefCell<Vec<(String, String)>>,
        /// Which of them are listed.
        pub found: RefCell<Vec<usize>>,
        pub chosen: Cell<Option<usize>>,
        /// Which of those listed Enter takes.
        pub marked: Cell<Option<usize>>,
        /// The rows in use, each by which of those listed it shows.
        pub rows: RefCell<Vec<(u32, gtk::Box)>>,
        pub heard: RefCell<Option<Heard>>,
        /// Under the list, if it leads elsewhere too, and what that does.
        pub more: gtk::Button,
        pub run: RefCell<Option<Rc<dyn Fn()>>>,
    }

    impl Default for Combo {
        fn default() -> Combo {
            Combo {
                spoken: RefCell::default(),
                button: gtk::ToggleButton::new(),
                words: gtk::Label::new(None),
                popover: glib::Object::builder()
                    .property("accessible-role", gtk::AccessibleRole::ListBox)
                    .build(),
                search: gtk::SearchEntry::new(),
                nothing: gtk::Label::new(None),
                list: gtk::ListView::new(None::<gtk::SelectionModel>, None::<gtk::ListItemFactory>),
                model: gtk::StringList::new(&[]),
                choices: RefCell::default(),
                found: RefCell::default(),
                chosen: Cell::default(),
                marked: Cell::default(),
                rows: RefCell::default(),
                heard: RefCell::default(),
                more: gtk::Button::new(),
                run: RefCell::default(),
            }
        }
    }

    impl std::fmt::Debug for Combo {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Combo")
                .field("choices", &self.choices)
                .field("chosen", &self.chosen)
                .finish_non_exhaustive()
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Combo {
        const NAME: &'static str = "SkyarchCombo";
        type Type = super::Combo;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            // As GTK's drop-down, for the same look.
            class.set_css_name("dropdown");
            class.set_accessible_role(gtk::AccessibleRole::ComboBox);
        }
    }

    impl ObjectImpl for Combo {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build();
        }

        fn dispose(&self) {
            self.popover.unparent();
            self.button.unparent();
        }
    }

    impl WidgetImpl for Combo {
        fn request_mode(&self) -> SizeRequestMode {
            self.button.request_mode()
        }

        fn measure(&self, along: Orientation, across: i32) -> (i32, i32, i32, i32) {
            self.button.measure(along, across)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let all = Allocation::new(0, 0, width, height);
            self.button.size_allocate(&all, baseline);
            // The list is as wide as this at least.
            self.popover.set_size_request(width, -1);
            self.popover.present();
        }

        fn focus(&self, direction: DirectionType) -> bool {
            if self.popover.is_visible() {
                self.popover.child_focus(direction)
            } else {
                self.button.child_focus(direction)
            }
        }

        fn grab_focus(&self) -> bool {
            self.button.grab_focus()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen reader names what has the keyboard, not what is around it. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn each_part_that_takes_the_keyboard_has_a_name() {
        gtk::init().expect("a display");
        let combo = Combo::new("Model");
        combo.set_choices(vec![("a".into(), "One".into())]);
        let imp = combo.imp();
        let parts: [&gtk::Accessible; 5] = [
            combo.upcast_ref(),
            imp.button.upcast_ref(),
            imp.popover.upcast_ref(),
            imp.search.upcast_ref(),
            imp.list.upcast_ref(),
        ];
        for part in parts {
            let named = gtk::test_accessible_has_property(part, gtk::AccessibleProperty::Label);
            assert!(named, "{part:?}");
        }
    }
}
