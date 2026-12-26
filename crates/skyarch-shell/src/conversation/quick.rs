//! The card's quick search: suggestions under the field to ask in, as you type (`search`), and
//! a line of key hints below them. Enter always asks the agent. Tab (or Down) moves to the
//! suggestions, Up and Down move between them, Enter or a click opens one, and Escape, Shift+Tab
//! or Up from the first goes back to typing. So does typing on: what is typed goes into the field,
//! and Enter asks again. Super with Enter or a click opens the one chosen on the next free workspace
//! (`apart`). Super with Enter in the field asks in a new chat on one, which is the view's.
//!
//! A slash lists the skills instead, at once, and each letter narrows them (`skills`). The first is chosen already:
//! Enter or a click puts its name in the field, where the person writes on. That works in a pinned chat too, with
//! the list over the field ([`Quick::skills`]).

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Align, Label, Orientation, gdk, gio, glib};

use super::WRITE_SKILL;
use super::search::{self, Suggestion, Target};
use super::skills;
use crate::apart::{self, Super};
use crate::tasks;
use skyarch_settings::app_icon::AppIcon;
use skyarch_skills::SkillKind;
use skyarch_ui::{self as ui, Tone};

/// The suggestions for some text.
pub type Find = Box<dyn Fn(&str) -> Vec<Suggestion>>;

/// Opens one, here or apart.
pub type Open = Box<dyn Fn(&Suggestion, bool)>;

/// What the quick search asks of its owner: the suggestions for some text, and to open one, where the person
/// is or apart.
pub struct Quick {
    pub find: Find,
    pub open: Open,
    /// The workspace for a request that is asked apart now.
    pub next: Box<dyn Fn() -> Option<i64>>,
}

impl Quick {
    /// One that searches nothing: the field has only the skills to suggest.
    pub fn skills() -> Quick {
        Quick {
            find: Box::new(|_| Vec::new()),
            open: Box::new(|chosen, _| match chosen.target {
                Target::Page(page) => tasks::open_settings(page),
                // The card has the field for it.
                Target::Written => {
                    if let Some(shell) = gio::Application::default() {
                        let workflow = SkillKind::Workflow.to_string().to_variant();
                        shell.activate_action(WRITE_SKILL, Some(&workflow));
                    }
                }
                _ => {}
            }),
            next: Box::new(|| None),
        }
    }
}

/// Which skills the list has for the field, if it isn't the search that it shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Names {
    #[default]
    None,
    /// Those for the word here, in bytes, of which so much is before the cursor.
    Word(Range<usize>, usize),
    /// One that the text calls and that is off: it is to be turned on before the text is sent.
    Off,
}

/// The tallest the list of suggestions gets before it scrolls, in layout pixels: room for three under
/// their heading. It ends with a whole one ([`QuickSearch::fit`]).
pub const LIST_MAX: i32 = 240;
/// The same for the list that a slash opens, at the usual text size: room for six under their heading.
pub const NAMES_MAX: i32 = 396;
/// An app's icon in a suggestion, in layout pixels.
const ICON: i32 = 24;
/// How long typing pauses before the suggestions follow it, so that a word typed quickly is
/// searched once, not once a letter.
const SETTLE: Duration = Duration::from_millis(150);

pub struct QuickSearch {
    /// The list, in a scroller that grows with it up to [`LIST_MAX`].
    pub scroller: gtk::ScrolledWindow,
    list: gtk::ListBox,
    /// The key hints, under the field.
    pub hints: gtk::Box,
    typing: gtk::Box,
    choosing: gtk::Box,
    /// What Enter does in the field, and what it does with Super.
    here: gtk::Box,
    there: gtk::Box,
    /// What Enter does while the skills are listed.
    pick: gtk::Box,
    /// And Escape, without them and with them.
    hide: gtk::Box,
    shut: gtk::Box,
    /// What Enter does on a suggestion, and on a skill.
    open: gtk::Box,
    choose: gtk::Box,
    names: RefCell<Names>,
    /// The list is over the field, not under it.
    over: Cell<bool>,
    goes: Label,
    tab: gtk::Box,
    /// What Enter and Escape do in the field, in words.
    enter: Label,
    escape: Label,
    /// The field is for the person's developer agent.
    develops: Cell<bool>,
    /// Something is attached: the field asks the agent, and searches nothing.
    asks: Cell<bool>,
    shown: Rc<RefCell<Vec<Suggestion>>>,
    quick: Quick,
    /// The hint for Super on each, what Super is, and the workspace they name while it is held.
    aparts: RefCell<Vec<apart::Hint>>,
    held: Cell<Super>,
    /// The keyboard is in the list, not in the field.
    chooses: Cell<bool>,
    lit: Cell<Option<i64>>,
    /// The search waiting for typing to settle.
    pending: RefCell<Option<glib::SourceId>>,
    /// Called once the suggestions have changed.
    after: RefCell<Option<Box<dyn Fn()>>>,
}

impl QuickSearch {
    /// The suggestions for `entry`, hidden until it has text that matches.
    pub fn new(entry: &gtk::Entry, quick: Quick) -> Rc<QuickSearch> {
        let list: gtk::ListBox = glib::Object::builder()
            .property("selection-mode", gtk::SelectionMode::None)
            .property("activate-on-single-click", true)
            .build();
        list.add_css_class("suggestions");
        list.update_property(&[gtk::accessible::Property::Label("Suggestions")]);
        let shown: Rc<RefCell<Vec<Suggestion>>> = Rc::default();
        let kinds = shown.clone();
        list.set_header_func(move |row, before| {
            let kinds = kinds.borrow();
            let kind = |row: &gtk::ListBoxRow| kinds.get(row.index() as usize).map(|s| s.kind);
            let this = kind(row);
            if this.is_some() && this != before.and_then(kind) {
                let label = Label::new(this.map(|k| k.label().to_uppercase()).as_deref());
                label.add_css_class("group");
                label.set_xalign(0.0);
                row.set_header(Some(&label));
            } else {
                row.set_header(None::<&gtk::Widget>);
            }
        });
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("suggestions-scroller");
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_propagate_natural_height(true);
        scroller.set_max_content_height(LIST_MAX);
        scroller.set_child(Some(&list));
        scroller.set_visible(false);

        let typing = gtk::Box::new(Orientation::Horizontal, 14);
        let here = keys(&["↵"], "Ask skyarch");
        typing.append(&here);
        let pick = keys(&["↵"], "Choose");
        pick.set_visible(false);
        typing.append(&pick);
        let (there, goes) = (keys(&["↵"], ""), Label::new(None));
        there.last_child().inspect(|empty| there.remove(empty));
        there.add_css_class("apart");
        there.add_css_class("lit");
        there.set_visible(false);
        goes.set_ellipsize(gtk::pango::EllipsizeMode::End);
        there.append(&goes);
        typing.append(&there);
        // In a word, for large text: at 200 % the three hints just fill the line.
        let tab = keys(&["Tab"], "Suggestions");
        tab.set_visible(false);
        typing.append(&tab);
        typing.append(&spacer());
        let hide = keys(&["Esc"], "Hide");
        typing.append(&hide);
        let words = |hint: &gtk::Box| hint.last_child().and_downcast::<Label>();
        let (enter, escape) = (words(&here), words(&hide));
        let shut = keys(&["Esc"], "Close the list");
        shut.set_visible(false);
        typing.append(&shut);
        let choosing = gtk::Box::new(Orientation::Horizontal, 14);
        choosing.append(&keys(&["↑", "↓"], "Move"));
        let (open, choose) = (keys(&["↵"], "Open"), keys(&["↵"], "Choose"));
        choose.set_visible(false);
        choosing.append(&open);
        choosing.append(&choose);
        choosing.append(&spacer());
        choosing.append(&keys(&["Esc"], "Back to typing"));
        choosing.set_visible(false);
        let hints = gtk::Box::new(Orientation::Vertical, 0);
        hints.add_css_class("keys");
        hints.append(&typing);
        hints.append(&choosing);

        let search = Rc::new(QuickSearch {
            scroller,
            list,
            hints,
            typing,
            choosing,
            tab,
            enter: enter.unwrap_or_default(),
            escape: escape.unwrap_or_default(),
            develops: Cell::default(),
            asks: Cell::default(),
            shown,
            quick,
            aparts: RefCell::default(),
            held: Cell::default(),
            chooses: Cell::default(),
            here,
            there,
            pick,
            hide,
            shut,
            open,
            choose,
            names: RefCell::default(),
            over: Cell::default(),
            goes,
            lit: Cell::new(None),
            pending: RefCell::default(),
            after: RefCell::default(),
        });

        // What can't be a search any more hides the suggestions at once, so that none is there to be
        // chosen under a message; other text searches once typing settles.
        let weak = Rc::downgrade(&search);
        entry.connect_changed(move |entry| {
            let Some(search) = weak.upgrade() else { return };
            if let Some(pending) = search.pending.take() {
                pending.remove();
            }
            if search.name(entry) {
                return;
            }
            let text = entry.text();
            // With a skill called it is a message.
            if search.asks.get() || !search::is_search(&text) || !skills::calls(&text).is_empty() {
                if search.is_shown() {
                    search.show("");
                }
                return;
            }
            let (weak, field) = (Rc::downgrade(&search), entry.downgrade());
            let pending = glib::timeout_add_local_once(SETTLE, move || {
                if let (Some(search), Some(entry)) = (weak.upgrade(), field.upgrade()) {
                    search.pending.take();
                    search.show(&entry.text());
                }
            });
            search.pending.replace(Some(pending));
        });

        // The cursor left the word that they are for.
        let weak = Rc::downgrade(&search);
        entry.connect_cursor_position_notify(move |entry| {
            if let Some(search) = weak.upgrade()
                && let Names::Word(word, _) = &*search.names.borrow()
                && skills::typing(&entry.text(), entry.position()).is_none_or(|(at, _)| at != *word)
            {
                // Not now: the text may still be changing under the cursor.
                let (search, entry) = (Rc::downgrade(&search), entry.downgrade());
                glib::idle_add_local_once(move || {
                    if let (Some(search), Some(entry)) = (search.upgrade(), entry.upgrade())
                        && matches!(&*search.names.borrow(), Names::Word(..))
                        && skills::typing(&entry.text(), entry.position()).is_none()
                    {
                        search.list_names(Names::None, Vec::new());
                    }
                });
            }
        });

        // From the field to the list.
        let to_list = gtk::EventControllerKey::new();
        to_list.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (weak, field) = (Rc::downgrade(&search), entry.downgrade());
        to_list.connect_key_pressed(move |_, key, _, modifiers| {
            let plain = !modifiers.intersects(
                gdk::ModifierType::SHIFT_MASK
                    | gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK,
            );
            if let (Some(search), Some(entry)) = (weak.upgrade(), field.upgrade())
                && search.name_key(
                    key,
                    plain && !modifiers.contains(gdk::ModifierType::SUPER_MASK),
                    &entry,
                )
            {
                return glib::Propagation::Stop;
            }
            if plain
                && matches!(key, gdk::Key::Tab | gdk::Key::Down)
                && let (Some(search), Some(entry)) = (weak.upgrade(), field.upgrade())
            {
                // Those for what the field holds now, which stay while one of them has the keyboard.
                search.catch_up(&entry);
                if let Some(first) = search.list.row_at_index(0) {
                    first.grab_focus();
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        entry.add_controller(to_list);

        // From the list back to the field. Before the card's own Escape, which hides it.
        let back = gtk::EventControllerKey::new();
        back.set_propagation_phase(gtk::PropagationPhase::Capture);
        let field = entry.downgrade();
        let list = search.list.downgrade();
        let chooses = Rc::downgrade(&search);
        back.connect_key_pressed(move |keys, key, _, held| {
            if apart::is_apart(key, held) {
                if let (Some(search), Some(entry)) = (chooses.upgrade(), field.upgrade())
                    && let Some(row) = search.list.focus_child().and_downcast()
                {
                    search.choose(&row, &entry, true);
                }
                return glib::Propagation::Stop;
            }
            let first = list
                .upgrade()
                .and_then(|list| list.row_at_index(0))
                .is_some_and(|row| row.has_focus());
            let does = on_suggestion(key, held, first);
            let Some(entry) = field.upgrade().filter(|_| does != Does::Stay) else {
                return glib::Propagation::Proceed;
            };
            entry.grab_focus_without_selecting();
            // In the middle of a text the word that is written goes on.
            if chooses.upgrade().is_none_or(|search| !search.has_names()) {
                entry.set_position(-1);
            }
            if does == Does::Type
                && let Some(text) = entry.delegate().and_downcast::<gtk::Text>()
            {
                keys.forward(&text);
            }
            glib::Propagation::Stop
        });
        search.list.add_controller(back);

        // The hints follow the keyboard.
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(&search);
        focus.connect_enter(move |_| {
            if let Some(search) = weak.upgrade() {
                search.hint(true);
            }
        });
        let weak = Rc::downgrade(&search);
        focus.connect_leave(move |_| {
            if let Some(search) = weak.upgrade() {
                search.hint(false);
            }
        });
        search.list.add_controller(focus);

        let weak = Rc::downgrade(&search);
        let field = entry.downgrade();
        search.list.connect_row_activated(move |_, row| {
            if let (Some(search), Some(entry)) = (weak.upgrade(), field.upgrade()) {
                search.choose(row, &entry, apart::is_held());
            }
        });
        search
    }

    /// Super is held now or not; `asks_on` is the workspace that the field asks on with it.
    pub fn is_held(&self, held: Super, asks_on: Option<i64>) {
        self.held.set(held);
        self.here
            .set_visible(asks_on.is_none() && !self.has_names());
        self.pick.set_visible(asks_on.is_none() && self.has_names());
        self.there.set_visible(asks_on.is_some());
        if let Some(number) = asks_on {
            self.goes.set_label(&self.asks_on(number));
        }
        self.light();
        self.say(asks_on);
    }

    /// The workspace for what the field sends apart now: a request, or a developer agent, which is free as for an app.
    pub fn next(&self) -> Option<i64> {
        match self.develops.get() {
            true => apart::next(),
            false => (self.quick.next)(),
        }
    }

    /// The field is for the person's developer agent now, where Enter does what `enter` says, or for skyarch's again.
    pub fn develops(&self, enter: Option<&str>) {
        self.develops.set(enter.is_some());
        self.enter.set_label(enter.unwrap_or("Ask skyarch"));
        let escape = if enter.is_some() { "Back" } else { "Hide" };
        self.escape.set_label(escape);
    }

    /// Names the workspace anew, while Super is held.
    pub fn asks_on_next(&self) {
        self.is_held(self.held.get(), self.next());
    }

    /// What the lit hint says of the field, and a screen reader.
    fn asks_on(&self, workspace: i64) -> String {
        match self.develops.get() {
            true => format!("Start on workspace {workspace}"),
            false => format!("Ask on workspace {workspace}"),
        }
    }

    /// Searches at once for what `entry` holds, if that was still to come.
    fn catch_up(&self, entry: &gtk::Entry) {
        if let Some(pending) = self.pending.take() {
            pending.remove();
            self.show(&entry.text());
        }
    }

    /// Opens the suggestion in `row`, and the field is empty for the next words.
    fn choose(self: &Rc<Self>, row: &gtk::ListBoxRow, entry: &gtk::Entry, apart: bool) {
        let chosen = self.shown.borrow().get(row.index() as usize).cloned();
        if let Some(chosen) = chosen {
            if let Target::Skill(skill) = &chosen.target {
                self.put(skill, entry);
                return;
            }
            // The words beside the slash may be the wish.
            let kept = match (&chosen.target, &*self.names.borrow()) {
                (Target::Written, Names::Word(word, _)) => without(&entry.text(), word.clone()),
                _ => String::new(),
            };
            entry.set_text(&kept);
            entry.set_position(-1);
            (self.quick.open)(&chosen, apart);
        }
    }

    /// Shows on the suggestions what Super does to the one that is chosen.
    fn light(&self) {
        let any = self.held.get() != Super::Up && !self.shown.borrow().is_empty();
        self.lit.set(any.then(apart::next).flatten());
        for hint in self.aparts.borrow().iter() {
            hint.light(self.lit.get());
        }
    }

    /// Tells a screen reader what is lit: of the suggestion with the keyboard, or of the field.
    fn say(&self, asks_on: Option<i64>) {
        let words = match (self.chooses.get(), self.lit.get(), asks_on) {
            (true, Some(number), _) => apart::goes(number),
            (false, _, Some(number)) => self.asks_on(number),
            _ => return,
        };
        let medium = gtk::AccessibleAnnouncementPriority::Medium;
        self.hints.announce(&words, medium);
    }

    /// Calls `after` each time the suggestions change.
    pub fn connect_shown(&self, after: impl Fn() + 'static) {
        self.after.replace(Some(Box::new(after)));
    }

    /// Whether the field, which holds `text`, only asks from now on.
    pub fn only_asks(&self, asks: bool, text: &str) {
        if asks == self.asks.replace(asks) {
            return;
        }
        if let Some(pending) = self.pending.take() {
            pending.remove();
        }
        let searches = !asks && search::is_search(text) && skills::calls(text).is_empty();
        if searches || self.is_shown() {
            self.show(if searches { text } else { "" });
        }
    }

    /// Whether suggestions show.
    pub fn is_shown(&self) -> bool {
        self.scroller.is_visible()
    }

    /// Makes the list as tall as it would like to be at this `width`, up to as many whole suggestions as
    /// go into `most`, and says how tall that is; 0 while there is none. Only the skills take more than
    /// [`LIST_MAX`].
    pub fn fit(&self, width: i32, most: i32) -> i32 {
        if !self.is_shown() {
            return 0;
        }
        let most = match self.has_names() {
            true => most,
            false => most.min(LIST_MAX),
        };
        let tall = |widget: &gtk::Widget| widget.measure(Orientation::Vertical, width).1;
        let rows = (0..).map_while(|at| self.list.row_at_index(at));
        let rows =
            rows.map(|row| row.header().map_or(0, |header| tall(&header)) + tall(row.upcast_ref()));
        let height = whole(tall(self.list.upcast_ref()), rows, most);
        self.scroller.set_min_content_height(-1);
        self.scroller.set_max_content_height(height);
        // Over the field it gives way in a window that gets lower while it is open.
        if !self.over.get() {
            self.scroller.set_min_content_height(height);
        }
        height
    }

    /// Shows the suggestions for `text`.
    fn show(&self, text: &str) {
        let found = match text {
            "" => Vec::new(),
            text => (self.quick.find)(text),
        };
        self.names.replace(Names::None);
        self.show_all(found);
    }

    /// Shows the skills in `found` for what `names` says, or none any more.
    fn list_names(&self, names: Names, found: Vec<Suggestion>) {
        self.names.replace(names);
        self.show_all(found);
        // Where typing goes on, Enter takes the first.
        if self.has_names()
            && let Some(first) = self.list.row_at_index(0)
        {
            first.add_css_class("first");
        }
    }

    fn has_names(&self) -> bool {
        *self.names.borrow() != Names::None
    }

    /// The list goes over the field from now on.
    pub fn is_over_field(&self) {
        self.over.set(true);
    }

    /// Lists the skills for the name that is typed in `entry`, if one is; none while the field is for a developer agent.
    pub fn name(&self, entry: &gtk::Entry) -> bool {
        let (text, cursor) = (entry.text(), entry.position());
        if !self.develops.get()
            && let Some((word, typed)) = skills::typing(&text, cursor)
            && let Some(found) = skills::suggest(&text, cursor)
        {
            self.list_names(Names::Word(word, typed), found);
            return true;
        }
        if self.has_names() {
            self.list_names(Names::None, Vec::new());
        }
        false
    }

    /// What `key` does in `entry` while the skills are listed; false if that is nothing of theirs. `plain`: no other
    /// key is held.
    fn name_key(self: &Rc<Self>, key: gdk::Key, plain: bool, entry: &gtk::Entry) -> bool {
        if !plain || !self.has_names() {
            return false;
        }
        let row = |at| self.list.row_at_index(at);
        match key {
            gdk::Key::Return | gdk::Key::KP_Enter => {
                let written = match &*self.names.borrow() {
                    Names::Word(word, _) => entry.text().get(word.clone()).map(str::to_owned),
                    _ => None,
                };
                let Some(first) = row(0) else { return false };
                // It is written out: the text is sent.
                let calls = written.map(|word| skills::calls(&word)).unwrap_or_default();
                if calls.iter().any(|call| !call.off) {
                    self.list_names(Names::None, Vec::new());
                    return false;
                }
                self.choose(&first, entry, false);
                true
            }
            gdk::Key::Escape => {
                self.list_names(Names::None, Vec::new());
                true
            }
            // The first is chosen already.
            gdk::Key::Down | gdk::Key::KP_Down => row(1)
                .or_else(|| row(0))
                .is_some_and(|row| row.grab_focus()),
            gdk::Key::Up | gdk::Key::KP_Up if self.over.get() => (0..)
                .map_while(row)
                .last()
                .is_some_and(|row| row.grab_focus()),
            _ => false,
        }
    }

    /// Puts the call of `skill` in `entry`, for the word that is typed of it or for what was searched, and turns it
    /// on if it's off.
    fn put(self: &Rc<Self>, skill: &skyarch_skills::Listed, entry: &gtk::Entry) {
        let text = entry.text();
        let word = match self.names.take() {
            Names::Word(word, _) => Some(word),
            Names::None => Some(0..text.len()),
            Names::Off => None,
        };
        self.list_names(Names::None, Vec::new());
        let end = i32::from(entry.text_length());
        let (text, cursor) = match word {
            Some(word) if word.end <= text.len() => skills::completed(&text, word, &skill.id),
            _ => (text.into(), end),
        };
        entry.set_text(&text);
        entry.grab_focus_without_selecting();
        entry.set_position(cursor);
        if skill.is_on() {
            return;
        }
        let (search, field) = (Rc::downgrade(self), entry.downgrade());
        let id = skill.id.clone();
        glib::spawn_future_local(async move {
            let turned = skills::turn_on(id).await;
            let (Some(search), Some(entry)) = (search.upgrade(), field.upgrade()) else {
                return;
            };
            // It says why under the name, unless that is gone by now.
            if let Some(Err(why)) = turned
                && let Some(mut off) = skills::off_in(&entry.text())
            {
                off.detail = format!("Still off. {why}");
                search
                    .scroller
                    .announce(&off.detail, gtk::AccessibleAnnouncementPriority::High);
                search.list_names(Names::Off, vec![off]);
            }
        });
    }

    /// Whether `text` calls a skill that is off, which the list then has, to be turned on first.
    pub fn asks_for_off(&self, text: &str) -> bool {
        let Some(off) = skills::off_in(text) else {
            return false;
        };
        self.list_names(Names::Off, vec![off]);
        true
    }

    fn show_all(&self, found: Vec<Suggestion>) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        *self.shown.borrow_mut() = found;
        let mut hints = Vec::new();
        for suggestion in self.shown.borrow().iter() {
            let hint = apart::Hint::new();
            self.list.append(&row(suggestion, &hint));
            hints.push(hint);
        }
        self.aparts.replace(hints);
        let any = !self.shown.borrow().is_empty();
        self.scroller.set_visible(any);
        self.tab.set_visible(any && !self.has_names());
        self.hint(false);
        if let Some(after) = &*self.after.borrow() {
            after();
        }
    }

    fn hint(&self, choosing: bool) {
        let names = self.has_names() && !self.shown.borrow().is_empty();
        self.pick.set_visible(names);
        self.hide.set_visible(!names);
        self.shut.set_visible(names);
        self.open.set_visible(!names);
        self.choose.set_visible(names);
        self.here.set_visible(!names && !self.there.is_visible());
        // The one with the keyboard is chosen then.
        if let Some(first) = self.list.row_at_index(0).filter(|_| names) {
            match choosing {
                true => first.remove_css_class("first"),
                false => first.add_css_class("first"),
            }
        }
        self.typing.set_visible(!choosing);
        self.choosing.set_visible(choosing);
        self.chooses.set(choosing);
        self.light();
    }
}

/// How tall a list is that would like to be `natural`, with `rows` of these heights: at `most` so much, and then
/// up to the end of a row, unless not even the first goes into it.
fn whole(natural: i32, rows: impl Iterator<Item = i32>, most: i32) -> i32 {
    if natural <= most {
        return natural;
    }
    let ends = rows.scan(0, |end, row| {
        *end += row;
        Some(*end)
    });
    ends.take_while(|end| *end <= most).last().unwrap_or(most)
}

/// What a key does while a suggestion has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    /// What the list does with it.
    Stay,
    /// It goes back to the field.
    Back,
    /// It is typed there: the person writes on.
    Type,
}

/// With the modifiers `held`, on the `first` suggestion or a later one.
fn on_suggestion(key: gdk::Key, held: gdk::ModifierType, first: bool) -> Does {
    let shortcut = held.intersects(
        gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK,
    );
    match key {
        gdk::Key::Escape | gdk::Key::ISO_Left_Tab => Does::Back,
        gdk::Key::Up | gdk::Key::KP_Up if first => Does::Back,
        _ if shortcut => Does::Stay,
        gdk::Key::BackSpace => Does::Type,
        // Enter and Tab are characters too, but no letters.
        _ if key.to_unicode().is_some_and(|c| !c.is_control()) => Does::Type,
        _ if begins_a_letter(key) => Does::Type,
        _ => Does::Stay,
    }
}

/// `text` without what is at `word`.
fn without(text: &str, word: Range<usize>) -> String {
    let before = text.get(..word.start).unwrap_or_default().trim_end();
    let after = text.get(word.end..).unwrap_or_default().trim_start();
    format!("{before} {after}").trim().to_owned()
}

/// Whether `key` is a dead key or the compose key: no letter yet, but the next keys make one with it.
fn begins_a_letter(key: gdk::Key) -> bool {
    key == gdk::Key::Multi_key || key.name().is_some_and(|name| name.starts_with("dead_"))
}

/// A suggestion: its icon, its title with the matched parts in bold, what or where it is, and
/// what Enter does while it has the focus.
fn row(suggestion: &Suggestion, apart: &apart::Hint) -> gtk::ListBoxRow {
    let line = gtk::Box::new(Orientation::Horizontal, 12);
    let image = match &suggestion.target {
        Target::App(app) => {
            let image = gtk::Image::new();
            AppIcon::of(app).show(&image);
            image
        }
        Target::File { path, folder } => {
            let kind = if *folder {
                glib::GString::from("inode/directory")
            } else {
                gio::content_type_guess(Some(path), None).0
            };
            gtk::Image::from_gicon(&gio::content_type_get_icon(&kind))
        }
        Target::Written => ui::icon("lucide-plus-symbolic"),
        Target::Skill(_) | Target::Page(_) => {
            let image = ui::icon("lucide-book-open-symbolic");
            image.add_css_class("skill");
            image
        }
    };
    image.set_pixel_size(ICON);
    image.add_css_class("icon");
    line.append(&image);
    let words = gtk::Box::new(Orientation::Vertical, 1);
    words.set_hexpand(true);
    words.set_valign(Align::Center);
    let title = Label::new(None);
    title.set_markup(&marked(&suggestion.title, &suggestion.marks));
    title.add_css_class("title");
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let skill = match &suggestion.target {
        Target::Skill(skill) => Some(skill),
        _ => None,
    };
    let off = skill.is_some_and(|skill| !skill.is_on());
    if off {
        let line = gtk::Box::new(Orientation::Horizontal, 8);
        line.append(&title);
        line.append(&ui::badge("Off", Tone::Plain));
        words.append(&line);
    } else {
        words.append(&title);
    }
    let detail = Label::new(Some(&suggestion.detail));
    detail.add_css_class("detail");
    detail.set_xalign(0.0);
    // Of a path the end says as much as the beginning.
    detail.set_ellipsize(match &suggestion.target {
        Target::File { .. } => gtk::pango::EllipsizeMode::Middle,
        _ => gtk::pango::EllipsizeMode::End,
    });
    words.append(&detail);
    line.append(&words);
    let opens = matches!(suggestion.target, Target::App(_) | Target::File { .. });
    if opens {
        line.append(apart.root());
    }
    let does = match skill {
        // Those with tools show first what they may do.
        Some(skill) if off && !skill.tools.is_empty() => "Turn on…",
        Some(_) if off => "Turn on",
        Some(_) => "Choose",
        None => "Open",
    };
    let open = keys(&["↵"], does);
    open.add_css_class("open");
    open.set_valign(Align::Center);
    line.append(&open);
    let row = gtk::ListBoxRow::new();
    row.add_css_class("suggestion");
    row.set_child(Some(&line));
    let is_off = if off { ", off" } else { "" };
    row.update_property(&[
        gtk::accessible::Property::Label(&format!(
            "{}{is_off}, {}",
            suggestion.title, suggestion.detail
        )),
        gtk::accessible::Property::Description(&if opens {
            apart::spoken()
        } else {
            does.to_owned()
        }),
    ]);
    row
}

/// `text` as Pango markup, the `marks` (byte ranges) in bold.
fn marked(text: &str, marks: &[(usize, usize)]) -> String {
    let mut markup = String::new();
    let mut at = 0;
    for &(start, end) in marks {
        let (Some(before), Some(mark)) = (text.get(at..start), text.get(start..end)) else {
            continue;
        };
        markup += &glib::markup_escape_text(before);
        markup += &format!("<b>{}</b>", glib::markup_escape_text(mark));
        at = end;
    }
    markup += &glib::markup_escape_text(text.get(at..).unwrap_or_default());
    markup
}

/// A key hint: the keys as small caps, then what they do. With large text the words are cut short
/// rather than make the card wider: the chat above would move.
fn keys(names: &[&str], does: &str) -> gtk::Box {
    let hint = gtk::Box::new(Orientation::Horizontal, 6);
    for name in names {
        let key = Label::new(Some(name));
        key.add_css_class("key");
        key.set_valign(Align::Center);
        hint.append(&key);
    }
    let does = Label::new(Some(does));
    does.set_valign(Align::Center);
    does.set_ellipsize(gtk::pango::EllipsizeMode::End);
    hint.append(&does);
    hint
}

fn spacer() -> gtk::Box {
    let spacer = gtk::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    spacer
}

#[cfg(test)]
mod tests {
    use gtk::gdk::{Key, ModifierType};

    use super::{Does, marked, on_suggestion, whole};

    #[test]
    fn whoever_types_on_is_back_in_the_field() {
        let none = ModifierType::empty();
        for key in [Key::a, Key::space, Key::Adiaeresis, Key::BackSpace] {
            assert_eq!(on_suggestion(key, none, false), Does::Type, "{key:?}");
        }
        // Half a letter: the other half is typed in the field, so this one has to be there too.
        for key in [Key::dead_acute, Key::dead_circumflex, Key::Multi_key] {
            assert_eq!(on_suggestion(key, none, false), Does::Type, "{key:?}");
            let shift = ModifierType::SHIFT_MASK;
            assert_eq!(on_suggestion(key, shift, true), Does::Type, "{key:?}");
        }
        for key in [
            Key::Return,
            Key::KP_Enter,
            Key::Down,
            Key::Tab,
            Key::Shift_L,
        ] {
            assert_eq!(on_suggestion(key, none, true), Does::Stay, "{key:?}");
        }
        assert_eq!(on_suggestion(Key::Up, none, true), Does::Back);
        assert_eq!(on_suggestion(Key::Up, none, false), Does::Stay);
        assert_eq!(on_suggestion(Key::Escape, none, false), Does::Back);
        let control = ModifierType::CONTROL_MASK;
        assert_eq!(on_suggestion(Key::a, control, false), Does::Stay);
    }

    #[test]
    fn a_list_that_scrolls_ends_with_a_whole_suggestion() {
        // The first with its heading, and 6 of the list's own under the last.
        let rows = [84, 58, 58, 58, 58];
        let tall =
            |rows: &[i32], most| whole(rows.iter().sum::<i32>() + 6, rows.iter().copied(), most);
        assert_eq!(tall(&rows, 240), 200);
        assert_eq!(tall(&rows, 200), 200);
        assert_eq!(tall(&rows, 199), 142);
        assert_eq!(tall(&rows[..3], 240), 206, "all of them");
        // With no room for one it is cut, and scrolls.
        assert_eq!(tall(&rows, 60), 60);
    }

    #[test]
    fn marks_are_bold_and_the_rest_escaped() {
        assert_eq!(marked("a&b display", &[(4, 8)]), "a&amp;b <b>disp</b>lay");
        assert_eq!(marked("plain", &[]), "plain");
    }
}
