//! A list to choose one from, closed to the one chosen (shadcn's Select and Combobox): GTK's
//! drop-down, by IDs instead of positions, or [`Combo`] with a search for long lists.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Label, glib};

use crate::combo::Combo;

/// What a list says while nothing is chosen.
pub(crate) const CHOOSE: &str = "Choose…";

/// Told the ID that the person chose.
pub(crate) type Heard = Rc<dyn Fn(&str)>;

/// What stands after the choices and is none of them: its words, and what it does.
pub(crate) type More = (String, Rc<dyn Fn()>);

/// One of several, each an ID and its words.
#[derive(Debug, Clone)]
pub struct Select(Kind);

#[derive(Debug, Clone)]
enum Kind {
    Short(Short),
    Long(Combo),
}

impl Select {
    /// An empty one, named `spoken`.
    pub fn new(spoken: &str) -> Select {
        Select(Kind::Short(Short::new(spoken)))
    }

    /// One whose open list starts with a search, for more choices than fit a screen.
    pub fn searchable(spoken: &str) -> Select {
        Select(Kind::Long(Combo::new(spoken)))
    }

    pub fn root(&self) -> &gtk::Widget {
        match &self.0 {
            Kind::Short(short) => short.dropdown.upcast_ref(),
            Kind::Long(long) => long.upcast_ref(),
        }
    }

    /// The choices: each one's ID and words. The one chosen stays, if it's still among them. An
    /// open list isn't disturbed by the same choices again.
    pub fn set_choices<I: AsRef<str>, W: AsRef<str>>(&self, choices: &[(I, W)]) {
        match &self.0 {
            Kind::Short(short) => short.set_choices(choices),
            Kind::Long(long) => long.set_choices(
                choices
                    .iter()
                    .map(|(id, words)| (id.as_ref().to_owned(), words.as_ref().to_owned()))
                    .collect(),
            ),
        }
    }

    /// Ends the open list with one more line, which leads elsewhere ("+ New model"): the person's pick of
    /// it calls `run`, and what was chosen stays.
    pub fn set_more(&self, words: &str, run: impl Fn() + 'static) {
        let more = (words.to_owned(), Rc::new(run) as Rc<dyn Fn()>);
        match &self.0 {
            Kind::Short(short) => short.set_more(more),
            Kind::Long(long) => long.set_more(more),
        }
    }

    /// Shows this one as chosen, or none; [`connect_chosen`](Self::connect_chosen) isn't told.
    pub fn choose(&self, id: Option<&str>) {
        match &self.0 {
            Kind::Short(short) => short.choose(id),
            Kind::Long(long) => long.choose(id),
        }
    }

    pub fn chosen(&self) -> Option<String> {
        match &self.0 {
            Kind::Short(short) => short.chosen(),
            Kind::Long(long) => long.chosen(),
        }
    }

    /// Calls `heard` with the ID the person chooses.
    pub fn connect_chosen(&self, heard: impl Fn(&str) + 'static) {
        match &self.0 {
            Kind::Short(short) => *short.heard.borrow_mut() = Some(Rc::new(heard)),
            Kind::Long(long) => long.connect_chosen(heard),
        }
    }
}

/// One without a search.
#[derive(Clone)]
struct Short {
    dropdown: gtk::DropDown,
    ids: Rc<RefCell<Vec<String>>>,
    more: Rc<RefCell<Option<More>>>,
    /// While the program changes it, not the person.
    quiet: Rc<Cell<bool>>,
    heard: Rc<RefCell<Option<Heard>>>,
}

impl std::fmt::Debug for Short {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Short").field("ids", &self.ids).finish()
    }
}

impl Short {
    fn new(spoken: &str) -> Short {
        let dropdown = dress_dropdown(gtk::DropDown::from_strings(&[]));
        crate::speak(&dropdown, spoken);
        // GTK's word for it is "(None)", which reads like a choice.
        if let Some(words) = words_for_none(&dropdown) {
            words.set_text(CHOOSE);
        }
        let select = Short {
            dropdown,
            ids: Rc::default(),
            more: Rc::default(),
            quiet: Rc::default(),
            heard: Rc::default(),
        };
        let (ids, more) = (select.ids.clone(), select.more.clone());
        let (quiet, heard) = (select.quiet.clone(), select.heard.clone());
        let chosen = Cell::new(gtk::INVALID_LIST_POSITION);
        select.dropdown.connect_selected_notify(move |dropdown| {
            let at = dropdown.selected();
            let id = ids.borrow().get(at as usize).cloned();
            let before = chosen.get();
            if quiet.get() || id.is_some() {
                chosen.set(at);
            }
            // GTK tells once more of the one gone back to below, which nobody chose anew.
            if quiet.get() || at == before {
                return;
            }
            if id.is_none() && at != gtk::INVALID_LIST_POSITION {
                // Not one of them: back to the one chosen.
                quiet.set(true);
                dropdown.set_selected(chosen.get());
                quiet.set(false);
                let more = more.borrow().clone();
                if let Some((_, run)) = more {
                    run();
                }
                return;
            }
            // Not held while it's called: it may well set the choices again.
            let heard = heard.borrow().clone();
            if let (Some(id), Some(heard)) = (id, heard) {
                heard(&id);
            }
        });
        select
    }

    fn set_choices<I: AsRef<str>, W: AsRef<str>>(&self, choices: &[(I, W)]) {
        let words: Vec<&str> = choices.iter().map(|(_, words)| words.as_ref()).collect();
        let ids = choices.iter().map(|(id, _)| id.as_ref().into()).collect();
        self.list(ids, words);
    }

    fn set_more(&self, more: More) {
        *self.more.borrow_mut() = Some(more);
        let ids = self.ids.borrow().clone();
        let model = self.dropdown.model().and_downcast::<gtk::StringList>();
        let words = (0..ids.len() as u32).filter_map(|at| model.as_ref()?.string(at));
        let words: Vec<_> = words.collect();
        self.list(ids, words.iter().map(|words| words.as_str()).collect());
    }

    /// Lists the choices, and what stands after them.
    fn list(&self, ids: Vec<String>, words: Vec<&str>) {
        let more = self.more.borrow().clone();
        let more = more.as_ref().map(|(words, _)| words.as_str());
        let words: Vec<&str> = words.into_iter().chain(more).collect();
        let model = self.dropdown.model().and_downcast::<gtk::StringList>();
        let same = *self.ids.borrow() == ids
            && model.is_some_and(|model| {
                model.n_items() as usize == words.len()
                    && words
                        .iter()
                        .enumerate()
                        .all(|(at, words)| model.string(at as u32).as_deref() == Some(*words))
            });
        if same {
            return;
        }
        let chosen = self.chosen();
        self.quietly(|| {
            *self.ids.borrow_mut() = ids;
            self.dropdown.set_model(Some(&gtk::StringList::new(&words)));
        });
        self.choose(chosen.as_deref());
    }

    fn choose(&self, id: Option<&str>) {
        let at = id.and_then(|id| self.ids.borrow().iter().position(|i| i == id));
        let at = at.map_or(gtk::INVALID_LIST_POSITION, |at| at as u32);
        if self.dropdown.selected() != at {
            self.quietly(|| self.dropdown.set_selected(at));
        }
    }

    fn chosen(&self) -> Option<String> {
        self.ids
            .borrow()
            .get(self.dropdown.selected() as usize)
            .cloned()
    }

    fn quietly(&self, change: impl FnOnce()) {
        let before = self.quiet.replace(true);
        change();
        self.quiet.set(before);
    }
}

/// What a drop-down says while nothing is chosen: the page "empty" of the stack in its button.
fn words_for_none(dropdown: &gtk::DropDown) -> Option<Label> {
    let stack: gtk::Stack = inside(dropdown.upcast_ref())?;
    stack.child_by_name("empty").and_downcast()
}

/// The first `W` inside `widget`: a part of one of GTK's own, which has no name for it.
fn inside<W: IsA<gtk::Widget>>(widget: &gtk::Widget) -> Option<W> {
    let mut child = widget.first_child();
    while let Some(part) = child {
        child = part.next_sibling();
        match part.downcast::<W>() {
            Ok(found) => return Some(found),
            Err(part) => {
                if let Some(found) = inside(&part) {
                    return Some(found);
                }
            }
        }
    }
    None
}

/// Has the list of `dropdown` open on the one chosen, for the keyboard and for the eye. GTK puts the
/// keyboard on the first line instead, and marks the one that the pointer was last over, or is now, though
/// nobody chose it: Enter then takes that one.
pub fn open_at_chosen(dropdown: &gtk::DropDown) {
    let popover: Option<gtk::Popover> = inside(dropdown.upcast_ref());
    let Some(popover) = popover else { return };
    let list: Option<gtk::ListView> = inside(popover.upcast_ref());
    let Some(list) = list else { return };
    let (dropdown, list) = (dropdown.downgrade(), list.downgrade());
    // Before GTK looks for a place for the keyboard, which it does when there is none.
    popover.connect_map(move |popover| {
        let (Some(from), Some(rows)) = (dropdown.upgrade(), list.upgrade()) else {
            return;
        };
        mark(&from, &rows);
        let keyboard = move |rows: &gtk::ListView| rows.root().and_then(|root| root.focus());
        let was_on = keyboard(&rows);
        // Once more when the list has its size, and the pointer it came under has told: until then it
        // can't be scrolled. Unless the person has gone on to another line.
        let (dropdown, list) = (dropdown.clone(), list.clone());
        once_laid_out(popover, move || {
            if let (Some(from), Some(rows)) = (dropdown.upgrade(), list.upgrade())
                && keyboard(&rows) == was_on
            {
                mark(&from, &rows);
            }
        });
    });
}

/// Puts the mark and the keyboard on the line of `rows` that is chosen in `dropdown`, or the keyboard
/// on the first.
fn mark(dropdown: &gtk::DropDown, rows: &gtk::ListView) {
    let Some(lines) = rows.model().and_downcast::<gtk::SingleSelection>() else {
        return;
    };
    let chosen = dropdown.selected();
    lines.set_selected(chosen);
    if lines.n_items() == 0 {
        return;
    }
    let line = if chosen < lines.n_items() { chosen } else { 0 };
    rows.scroll_to(line, gtk::ListScrollFlags::FOCUS, None);
    rows.grab_focus();
}

/// Calls `run` once `popover` has been open for a moment. A list that was never laid out doesn't know how
/// high its rows are, so not where it is scrolled to.
pub(crate) fn once_laid_out(popover: &gtk::Popover, run: impl Fn() + 'static) {
    let frames = Cell::new(0);
    popover.add_tick_callback(move |_, _| {
        frames.set(frames.get() + 1);
        if frames.get() < 3 {
            return glib::ControlFlow::Continue;
        }
        run();
        glib::ControlFlow::Break
    });
}

/// Dresses a drop-down of strings, and cuts the chosen item's words short where it is narrower
/// than they are; its open list shows them whole, and begins on the one chosen.
pub fn dress_dropdown(dropdown: gtk::DropDown) -> gtk::DropDown {
    dropdown.add_css_class("ui-select");
    dropdown.set_list_factory(dropdown.factory().as_ref());
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            let words = Label::new(None);
            words.set_xalign(0.0);
            words.set_ellipsize(gtk::pango::EllipsizeMode::End);
            item.set_child(Some(&words));
        }
    });
    factory.connect_bind(|_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>()
            && let Some(words) = item.child().and_downcast::<Label>()
            && let Some(chosen) = item.item().and_downcast::<gtk::StringObject>()
        {
            words.set_text(&chosen.string());
        }
    });
    dropdown.set_factory(Some(&factory));
    open_at_chosen(&dropdown);
    dropdown
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What stands after the choices never is the one chosen. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn the_line_after_the_choices_leaves_the_one_chosen() {
        gtk::init().expect("a display");
        for select in [Select::new("Model"), Select::searchable("Model")] {
            let (heard, run) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
            let (hears, runs) = (heard.clone(), run.clone());
            select.connect_chosen(move |_| hears.set(hears.get() + 1));
            select.set_choices(&[("a", "One"), ("b", "Two")]);
            select.choose(Some("b"));
            select.set_more("+ New model", move || runs.set(runs.get() + 1));
            assert_eq!(select.chosen().as_deref(), Some("b"));
            let pick = || match &select.0 {
                Kind::Short(short) => short.dropdown.set_selected(2),
                Kind::Long(long) => long.pick_more(),
            };
            pick();
            assert_eq!((heard.get(), run.get()), (0, 1));
            assert_eq!(select.chosen().as_deref(), Some("b"));
            // Still there, once and last, among other choices.
            select.set_choices(&[("b", "Two"), ("c", "Three")]);
            assert_eq!(select.chosen().as_deref(), Some("b"));
            pick();
            assert_eq!((heard.get(), run.get()), (0, 2));
            assert_eq!(select.chosen().as_deref(), Some("b"));
        }
    }

    /// "Choose…" while none of its choices is chosen, not GTK's "(None)". Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn a_short_list_asks_to_choose() {
        gtk::init().expect("a display");
        let select = Short::new("Model");
        select.set_choices(&[("a", "One"), ("b", "Two")]);
        select.choose(Some("gone"));
        assert_eq!(select.chosen(), None);
        let words = words_for_none(&select.dropdown).expect("GTK's words");
        assert_eq!(words.text(), CHOOSE);
        let stack = words.parent().and_downcast::<gtk::Stack>();
        let shows = |stack: &gtk::Stack| stack.visible_child_name().as_deref() == Some("empty");
        assert!(stack.as_ref().is_some_and(shows));
        select.choose(Some("b"));
        assert!(!stack.as_ref().is_some_and(shows));
    }

    /// Space and then Enter change nothing, wherever the pointer was before. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn an_open_list_begins_on_the_one_chosen() {
        gtk::init().expect("a display");
        let choices: Vec<(String, String)> = (0..12)
            .map(|at| (at.to_string(), format!("Number {at}")))
            .collect();
        let select = Short::new("Model");
        select.set_choices(&choices);
        let window = gtk::Window::new();
        window.set_child(Some(&select.dropdown));
        window.present();
        let popover: gtk::Popover = inside(select.dropdown.upcast_ref()).expect("its popover");
        let rows: gtk::ListView = inside(popover.upcast_ref()).expect("its list");
        let button: gtk::ToggleButton = inside(select.dropdown.upcast_ref()).expect("its button");
        let lines = || rows.model().and_downcast::<gtk::SingleSelection>();
        let marked = || lines().map(|lines| lines.selected());
        let with_keyboard = || {
            let focus = rows.root().and_then(|root| root.focus())?;
            let mut line = rows.first_child();
            let mut words = None;
            while let Some(this) = line {
                if focus == this {
                    words = inside::<Label>(&this).map(|label| label.text().to_string());
                }
                line = this.next_sibling();
            }
            words
        };
        let wait = || {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(400);
            while std::time::Instant::now() < until {
                glib::MainContext::default().iteration(false);
            }
        };
        wait();
        for at in [2, 9, 0, 11] {
            select.choose(Some(&at.to_string()));
            // The pointer went over another line the last time, and Escape closed the list.
            lines().expect("lines").set_selected(5);
            button.set_active(true);
            wait();
            assert_eq!(marked(), Some(at));
            assert_eq!(with_keyboard().as_deref(), Some(&*format!("Number {at}")));
            rows.emit_by_name::<()>("activate", &[&at]);
            wait();
            assert_eq!(select.chosen(), Some(at.to_string()));
        }
        window.destroy();
    }
}
