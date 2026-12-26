//! The agent's questions to the person: a card at the top of the screen, as the approval's, on the
//! workspace of the chat they are for (the daemon's `ai.skyarch.Questions1`).
//!
//! One request may ask several, and the card shows one at a time: the person goes back and forward,
//! changes what they answered and skips what they like, and nothing is sent until they send all of it.
//! Closing the card is an answer too: the agent hears that nobody answered. What they have so far is
//! kept while the card is away, as on another workspace.
//!
//! It never takes the keyboard by itself: they may be typing. It has it from a click on it, or from
//! Super+R, until they press Escape or click elsewhere ([`has_keyboard`]). It answers nothing in its
//! first moment ([`ARM`]), nor does Send in the first moment of the last question: a second click on
//! Next would land there.
//!
//! What the agent wrote is shown as plain text. An answer approves nothing: approvals have their own
//! card, which this one makes room for. It goes under it, or away where there isn't the height
//! ([`Asker::make_room`]). It is away too while something else needs the screen or the keyboard: the
//! map of all workspaces, the installer, the password, the veils for a picture.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::{Duration, Instant};

use async_channel::Sender;
use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Label, Orientation, gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use serde_json::{Value, json};

use crate::approval::{ARM, FreeArea, capitalized, label};
use crate::conversation::{Elsewhere, free_area};
use crate::cover::{self, Look};
use crate::fits::{OnScreen, SideBySide, goes_on};
use crate::runs::Id;
use crate::shortcuts;
use crate::watch::{self, Asked, Question, Update};
use crate::{password, picture};
use skyarch_ui::{Variant, button, icon_button, input, speak};

pub const NAMESPACE: &str = "skyarch-question";
/// The card's width, in layout pixels.
const WIDTH: i32 = 460;
/// The least that the question and its choices are shown in when they scroll: a few lines.
const LEAST: i32 = 96;
/// What its shadow has beside it on both sides together, and the edges of the card within that.
const SIDES: i32 = 64;
const EDGES: i32 = 34;
/// How much of the room for its shadow may be off the screen, or under the approval's.
const SHADOW: i32 = 24;
/// Under an approval it needs this height, or it goes.
const LEAST_UNDER: i32 = 280;
/// How long the approval takes to be on the screen, at most, and to have its size.
const LAID_OUT: [Duration; 2] = [Duration::from_millis(120), Duration::from_millis(500)];
/// The longest text the daemon takes for one question, in characters.
const MOST_WRITTEN: i32 = 2000;

thread_local! {
    static KEYBOARD: Cell<bool> = const { Cell::new(false) };
}

/// Whether the card has the keyboard: the person answers in it.
pub fn has_keyboard() -> bool {
    KEYBOARD.get()
}

/// What the person has answered so far, question by question, and the one they are at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Draft {
    at: usize,
    answers: Vec<Given>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Given {
    chosen: BTreeSet<usize>,
    text: String,
}

impl Given {
    fn is_empty(&self) -> bool {
        self.chosen.is_empty() && self.text.trim().is_empty()
    }
}

impl Draft {
    fn new(questions: usize) -> Draft {
        Draft {
            at: 0,
            answers: vec![Given::default(); questions],
        }
    }

    fn is_last(&self) -> bool {
        self.at + 1 >= self.answers.len()
    }

    fn here(&mut self) -> &mut Given {
        &mut self.answers[self.at]
    }

    /// Picks `choice` of the question they are at, or no longer; the only one unless `several` may be.
    fn choose(&mut self, choice: usize, on: bool, several: bool) {
        let chosen = &mut self.here().chosen;
        if !on {
            chosen.remove(&choice);
            return;
        }
        if !several {
            chosen.clear();
        }
        chosen.insert(choice);
    }

    fn next(&mut self) {
        self.at = (self.at + 1).min(self.answers.len().saturating_sub(1));
    }

    fn back(&mut self) {
        self.at = self.at.saturating_sub(1);
    }

    /// Leaves the question they are at without an answer, and goes on.
    fn skip(&mut self) {
        *self.here() = Given::default();
        self.next();
    }

    /// The numbers of the questions without an answer, from 1.
    fn open(&self) -> Vec<usize> {
        let open = |(at, given): (usize, &Given)| given.is_empty().then_some(at + 1);
        self.answers.iter().enumerate().filter_map(open).collect()
    }

    fn is_begun(&self) -> bool {
        self.answers.iter().any(|given| !given.is_empty())
    }

    /// As the daemon takes them: all at once, in the questions' order.
    fn sent(&self) -> Value {
        self.answers
            .iter()
            .map(|given| json!({ "chosen": given.chosen, "text": given.text.trim() }))
            .collect()
    }
}

/// Which questions the card shows on `workspace`: those it does while they wait, else the oldest there.
/// Where it isn't known where the person is, any, or they could wait unseen.
fn choose<'a>(waiting: &'a [Asked], workspace: &str, shown: Option<Id>) -> Option<&'a Asked> {
    let here = || {
        waiting.iter().filter(|asked| {
            workspace.is_empty() || asked.workspace.is_empty() || asked.workspace == workspace
        })
    };
    here()
        .find(|asked| Some(asked.id) == shown)
        .or_else(|| here().next())
}

/// What is said of the questions left open, before all is sent.
fn left_open(draft: &Draft) -> String {
    let open = draft.open();
    if !draft.is_last() || draft.answers.len() < 2 || open.is_empty() {
        return String::new();
    }
    if open.len() == draft.answers.len() {
        return "Nothing is answered yet. What you leave open is sent as skipped.".into();
    }
    let numbers: Vec<String> = open.iter().map(usize::to_string).collect();
    let (which, is) = match &*numbers {
        [one] => (format!("Question {one}"), "is"),
        [firsts @ .., last] => (format!("Questions {} and {last}", firsts.join(", ")), "are"),
        [] => unreachable!("some are open"),
    };
    format!("{which} {is} not answered, and sent as skipped.")
}

/// See [`Asker::connect_keyboard`].
type Told = Box<dyn Fn()>;

pub struct Asker {
    window: ApplicationWindow,
    layout: OnScreen,
    actions: SideBySide,
    /// All it says and the buttons; and what is there instead when that would be too wide.
    cards: [gtk::Box; 2],
    title: Label,
    /// Which of several this is: `2 of 3`.
    place: Label,
    upper: gtk::ScrolledWindow,
    /// The question they are at, made anew for each.
    page: gtk::Box,
    field: RefCell<Option<gtk::Entry>>,
    choices: RefCell<Vec<gtk::CheckButton>>,
    /// What is left open, and why the daemon didn't take the answers.
    open: Label,
    refused: [Label; 2],
    whose: Label,
    /// How to answer with the keyboard, or how to leave it.
    keys: Label,
    back: gtk::Button,
    skip: gtk::Button,
    next: gtk::Button,
    send: gtk::Button,
    free_area: Box<FreeArea>,
    waiting: RefCell<Vec<Asked>>,
    workspace: RefCell<String>,
    shown: RefCell<Option<Asked>>,
    drafts: RefCell<HashMap<Id, Draft>>,
    /// Since when it has been where it is, and since when it shows the question it does.
    since: Cell<Instant>,
    turned: Cell<Instant>,
    /// Something needs the screen for itself.
    held: Cell<bool>,
    /// The approval over the windows leaves no room for it.
    crowded: Cell<bool>,
    /// The answers are on their way to the daemon.
    answered: Cell<bool>,
    /// They pressed Close with something answered: the next press closes it.
    closing: Cell<bool>,
    keyboard: RefCell<Option<Told>>,
    updates: Sender<Update>,
}

impl Asker {
    pub fn new(app: &Application, updates: Sender<Update>) -> Rc<Asker> {
        Asker::on_screen(app, updates, free_area)
    }

    /// One on a screen whose free area is as large as `free_area` says.
    pub fn on_screen(
        app: &Application,
        updates: Sender<Update>,
        free_area: impl Fn(Option<&str>) -> Option<(i32, i32)> + 'static,
    ) -> Rc<Asker> {
        let window = ApplicationWindow::new(app);
        window.add_css_class("approval");
        window.set_title(Some("skyarch question"));
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some(NAMESPACE));
        window.set_anchor(Edge::Top, true);
        window.set_keyboard_mode(KeyboardMode::None);

        let card = card();
        let heading = gtk::Box::new(Orientation::Horizontal, 8);
        let dot = gtk::Box::new(Orientation::Horizontal, 0);
        dot.add_css_class("dot");
        dot.set_valign(Align::Center);
        heading.append(&dot);
        let title = label("", &["title"]);
        title.set_hexpand(true);
        heading.append(&title);
        let place = label("", &["hint"]);
        place.set_wrap(false);
        heading.append(&place);
        let close = icon_button("lucide-x-symbolic", "Close without answering");
        close.add_css_class("close");
        close.set_focus_on_click(false);
        heading.append(&close);
        card.append(&heading);

        let page = gtk::Box::new(Orientation::Vertical, 8);
        page.add_css_class("page");
        let upper = gtk::ScrolledWindow::new();
        upper.add_css_class("upper");
        upper.set_child(Some(&page));
        let more = label("It goes on: scroll to see all of it.", &["more"]);
        card.append(&goes_on(&upper, &more, LEAST, None));

        let open = label("", &["hint"]);
        card.append(&open);
        let below = gtk::Box::new(Orientation::Vertical, 2);
        let whose = label("", &["hint"]);
        let keys = label("", &["hint"]);
        below.append(&whose);
        below.append(&keys);
        card.append(&below);
        let refused = refusal();
        card.append(&refused);

        let answers = SideBySide::new();
        let actions = gtk::Box::new(Orientation::Horizontal, 0);
        actions.set_layout_manager(Some(answers.clone()));
        actions.add_css_class("actions");
        let back = button("Back", Variant::Outline);
        let skip = button("Skip", Variant::Outline);
        // One place for both: what they press goes on, or sends.
        let next = button("Next", Variant::Solid);
        let send = button("Send", Variant::Solid);
        let forward = gtk::Stack::new();
        forward.set_hhomogeneous(true);
        forward.add_named(&next, Some("next"));
        forward.add_named(&send, Some("send"));
        for each in [&back, &skip, &next, &send] {
            each.set_focus_on_click(false);
        }
        actions.append(&back);
        actions.append(&skip);
        actions.append(&forward);
        card.append(&actions);
        for (button, keys) in [(&back, "Alt+Left"), (&next, "Alt+Right")] {
            button.update_property(&[gtk::accessible::Property::KeyShortcuts(keys)]);
        }
        let (too_wide, refused_unseen, close_unseen) = too_wide();

        let asker = Rc::new_cyclic(|asker: &std::rc::Weak<Asker>| {
            let asker = asker.clone();
            let laid = Cell::new(None);
            let layout = OnScreen::new(move |now| {
                // Where it is as it was, a layout is no news.
                if laid.replace(Some(now)) == Some(now) || now.height <= now.wanted {
                    return;
                }
                // It got shorter. Not during the layout, which would lose it.
                let asker = asker.clone();
                glib::idle_add_local_once(move || {
                    if let Some(asker) = asker.upgrade() {
                        asker.window.set_default_size(1, 1);
                    }
                });
            });
            let root = gtk::Box::new(Orientation::Vertical, 0);
            root.set_layout_manager(Some(layout.clone()));
            root.append(&card);
            root.append(&too_wide);
            window.set_child(Some(&root));
            Asker {
                window,
                layout,
                actions: answers,
                cards: [card, too_wide],
                title,
                place,
                upper,
                page,
                field: RefCell::default(),
                choices: RefCell::default(),
                open,
                refused: [refused, refused_unseen],
                whose,
                keys,
                back,
                skip,
                next,
                send,
                free_area: Box::new(free_area),
                waiting: RefCell::default(),
                workspace: RefCell::new(watch::workspace_now().unwrap_or_default()),
                shown: RefCell::default(),
                drafts: RefCell::default(),
                since: Cell::new(Instant::now()),
                turned: Cell::new(Instant::now()),
                held: Cell::default(),
                crowded: Cell::default(),
                answered: Cell::default(),
                closing: Cell::default(),
                keyboard: RefCell::default(),
                updates,
            }
        });
        asker.listen(&close, &close_unseen);
        asker
    }

    fn listen(self: &Rc<Self>, close: &gtk::Button, close_unseen: &gtk::Button) {
        type Does = fn(&Rc<Asker>);
        let does: [(&gtk::Button, Does); 6] = [
            (&self.back, |asker| asker.turn(Draft::back)),
            (&self.skip, |asker| asker.turn(Draft::skip)),
            (&self.next, |asker| asker.turn(Draft::next)),
            (&self.send, |asker| asker.send()),
            (close, |asker| asker.close()),
            (close_unseen, |asker| asker.close()),
        ];
        for (button, does) in does {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(asker) = weak.upgrade() {
                    does(&asker);
                }
            });
        }
        // A press anywhere on the card is the person turning to it.
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(asker) = weak.upgrade()
                && asker.is_armed()
            {
                asker.take_keyboard(false);
            }
        });
        self.cards[0].add_controller(click);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, held| {
            let taken = weak.upgrade().is_some_and(|asker| asker.pressed(key, held));
            if taken {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        self.window.add_controller(keys);
    }

    /// The card's window, for the gallery's pictures.
    /// Whether it shows, or is about to go.
    pub fn is_there(&self) -> bool {
        self.window.is_visible()
    }

    #[cfg(test)]
    pub fn window(&self) -> &ApplicationWindow {
        &self.window
    }

    /// Calls `told` when the card takes the keyboard or lets go of it ([`has_keyboard`]).
    pub fn connect_keyboard(&self, told: impl Fn() + 'static) {
        *self.keyboard.borrow_mut() = Some(Box::new(told));
    }

    /// All that is asked now, oldest first.
    pub fn show(self: &Rc<Self>, waiting: &[Asked]) {
        *self.waiting.borrow_mut() = waiting.to_vec();
        self.drafts
            .borrow_mut()
            .retain(|id, _| waiting.iter().any(|asked| asked.id == *id));
        self.update();
    }

    /// The person is on `workspace` now.
    pub fn show_workspace(self: &Rc<Self>, workspace: &str) {
        if self.workspace.replace(workspace.to_owned()) != workspace {
            self.update();
        }
    }

    /// The approval's card may have changed, and something needs the screen for itself while `held`.
    /// This one goes under the approval then, and takes no answer for a moment where that `changed`.
    pub fn make_room(self: &Rc<Self>, held: bool, changed: bool) {
        self.held.set(held);
        if changed {
            self.since.set(Instant::now());
            for wait in LAID_OUT {
                let weak = Rc::downgrade(self);
                glib::timeout_add_local_once(wait, move || {
                    if let Some(asker) = weak.upgrade() {
                        asker.fit();
                        asker.update();
                    }
                });
            }
        }
        self.update();
    }

    /// The screens changed. The compositor closes the card with the one it was on, and GTK doesn't say so:
    /// it comes up anew.
    pub fn screens_changed(self: &Rc<Self>) {
        self.let_go();
        self.window.set_visible(false);
        self.look_again();
    }

    /// The password, the veils for a picture, or a bar or dock came or went.
    pub fn look_again(self: &Rc<Self>) {
        self.fit();
        self.update();
    }

    /// Whether the questions show.
    pub fn is_up(&self) -> bool {
        self.window.is_visible()
    }

    /// Tells when they come up or go.
    pub fn connect_shown(&self, told: impl Fn() + 'static) {
        self.window.connect_visible_notify(move |_| told());
    }

    /// Goes from over an approval, if it lies over some of it, and says whether it did.
    pub fn uncover(self: &Rc<Self>, look: Option<&Look>) -> bool {
        let covers = cover::uncover(look, &self.window, &self.cards[0], || {});
        if covers {
            self.look_again();
        }
        covers
    }

    /// Something happened outside the card: the keyboard goes back if the person turned to that.
    pub fn elsewhere(&self, what: &Elsewhere) {
        let turned = match what {
            // Not known where the card is: a press on it takes the keyboard again.
            Elsewhere::Pressed(x, y) => {
                has_keyboard()
                    && !cover::not_elsewhere(self.window.upcast_ref(), &self.cards[0])
                        .is_some_and(|ours| ours.iter().any(|area| area.holds(*x, *y)))
            }
            Elsewhere::Focus | Elsewhere::Workspace => true,
            _ => false,
        };
        if turned {
            self.let_go();
        }
    }

    /// The person asked for the keyboard with Super+R.
    pub fn take(&self) {
        self.take_keyboard(true);
    }

    fn take_keyboard(&self, focus: bool) {
        if !self.window.is_visible() || has_keyboard() || password::is_up() || picture::is_veiled()
        {
            return;
        }
        self.window.set_keyboard_mode(KeyboardMode::Exclusive);
        KEYBOARD.set(true);
        self.show_keys();
        if focus {
            self.window.set_focus_visible(true);
            self.focus();
        }
        self.tell_keyboard();
    }

    /// Gives the keyboard back to what had it.
    pub fn let_go(&self) {
        if !KEYBOARD.replace(false) {
            return;
        }
        self.window.set_keyboard_mode(KeyboardMode::None);
        self.show_keys();
        self.tell_keyboard();
    }

    fn tell_keyboard(&self) {
        if let Some(told) = self.keyboard.borrow().as_ref() {
            told();
        }
    }

    fn show_keys(&self) {
        self.keys.set_text(&match shortcuts::said("question") {
            _ if has_keyboard() => {
                "Esc goes back to your window, and keeps what you have answered.".into()
            }
            Some(keys) => format!("Click here or press {keys} to answer with the keyboard."),
            None => "Click here to answer with the keyboard.".to_owned(),
        });
    }

    fn is_armed(&self) -> bool {
        self.since.get().elapsed() >= ARM
    }

    fn update(self: &Rc<Self>) {
        let busy =
            self.held.get() || self.crowded.get() || password::is_up() || picture::is_veiled();
        let next = {
            let waiting = self.waiting.borrow();
            let shown = self.shown.borrow().as_ref().map(|asked| asked.id);
            let next = choose(&waiting, &self.workspace.borrow(), shown).cloned();
            if let Some(asked) = &next {
                self.whose.set_text(&whose(asked, waiting.len() - 1));
            }
            next
        };
        let same = *self.shown.borrow() == next;
        if !same {
            self.shown.replace(next.clone());
            self.answered.set(false);
            self.since.set(Instant::now());
        }
        let Some(asked) = next.filter(|_| !busy) else {
            self.let_go();
            self.window.set_visible(false);
            return;
        };
        if same && self.window.is_visible() {
            return;
        }
        if !same {
            // Another card has their eyes on it anew.
            self.let_go();
            let mut drafts = self.drafts.borrow_mut();
            let draft = drafts.entry(asked.id);
            draft.or_insert_with(|| Draft::new(asked.questions.len()));
        }
        self.show_answered();
        self.turn(|_| {});
        self.show_keys();
        self.since.set(Instant::now());
        // It may have to go under an approval, and there may be no room for it.
        self.fit();
        if self.crowded.get() {
            self.window.set_visible(false);
            return;
        }
        self.window.present();
        self.window.set_focus_visible(false);
    }

    /// Has it laid out for its screen, under the approval if one is up.
    fn fit(&self) {
        let area = (self.free_area)(None);
        let under = cover::approval_height().map_or(0, |height| (height - SHADOW).max(0));
        self.crowded
            .set(under > 0 && area.is_some_and(|(_, height)| height - under < LEAST_UNDER));
        if self.window.margin(Edge::Top) != under {
            self.window.set_margin(Edge::Top, under);
            self.since.set(Instant::now());
        }
        let width = area.map_or(WIDTH, |(width, _)| (width - SIDES).clamp(1, WIDTH));
        for card in &self.cards {
            card.set_size_request(width, -1);
        }
        self.actions
            .set_room(area.map(|(width, _)| width - SIDES - EDGES));
        self.layout
            .set_room(area.map(|(width, height)| (width, height - under + SHADOW)));
        // A layer window keeps the size of its largest content unless let shrink.
        self.window.set_default_size(1, 1);
    }

    /// Changes what they are at with `change`, and shows that.
    fn turn(self: &Rc<Self>, change: impl FnOnce(&mut Draft)) {
        if self.answered.get() {
            return;
        }
        let Some(asked) = self.shown.borrow().clone() else {
            return;
        };
        let draft = {
            let mut drafts = self.drafts.borrow_mut();
            let Some(draft) = drafts.get_mut(&asked.id) else {
                return;
            };
            change(draft);
            draft.clone()
        };
        let Some(question) = asked.questions.get(draft.at) else {
            return;
        };
        self.closing.set(false);
        self.turned.set(Instant::now());
        let count = asked.questions.len();
        let title = match question.heading.as_str() {
            "" => "The agent asks you",
            heading => heading,
        };
        self.title.set_text(title);
        self.place.set_text(&format!("{} of {count}", draft.at + 1));
        self.place.set_visible(count > 1);
        self.back.set_visible(count > 1);
        self.back.set_sensitive(draft.at > 0);
        self.skip.set_visible(count > 1);
        let forward: &gtk::Button = if draft.is_last() {
            &self.send
        } else {
            &self.next
        };
        if let Some(stack) = forward.parent().and_downcast::<gtk::Stack>() {
            stack.set_visible_child(forward);
        }
        self.say(question, &draft);
        self.note_open(&draft);
        let spoken = match count {
            1 => format!("The agent asks: {}", question.question),
            _ => format!(
                "The agent asks, question {} of {count}: {}",
                draft.at + 1,
                question.question
            ),
        };
        self.window
            .update_property(&[gtk::accessible::Property::Label(&spoken)]);
        self.upper.vadjustment().set_value(0.0);
        self.window.set_default_size(1, 1);
        if has_keyboard() {
            self.focus();
        }
    }

    /// Makes the page of `question` with what is answered of it.
    fn say(self: &Rc<Self>, question: &Question, draft: &Draft) {
        while let Some(old) = self.page.first_child() {
            self.page.remove(&old);
        }
        let given = &draft.answers[draft.at];
        self.page.append(&label(&question.question, &["action"]));
        let mut choices: Vec<gtk::CheckButton> = Vec::new();
        if !question.choices.is_empty() {
            if question.several {
                self.page
                    .append(&label("Choose as many as you like.", &["hint"]));
            }
            let role = match question.several {
                true => gtk::AccessibleRole::Group,
                false => gtk::AccessibleRole::RadioGroup,
            };
            let list: gtk::Box = glib::Object::builder()
                .property("orientation", Orientation::Vertical)
                .property("spacing", 6)
                .property("accessible-role", role)
                .build();
            speak(&list, &question.question);
            for (at, choice) in question.choices.iter().enumerate() {
                let button = gtk::CheckButton::new();
                button.add_css_class("choice");
                button.add_css_class("ui-radio-card");
                if question.several {
                    button.add_css_class("ui-check");
                }
                let words = gtk::Box::new(Orientation::Vertical, 2);
                words.append(&label(&choice.label, &["what"]));
                if !choice.about.is_empty() {
                    words.append(&label(&choice.about, &["hint"]));
                }
                button.set_child(Some(&words));
                let spoken = [&*choice.label, &*choice.about].join(". ");
                speak(&button, spoken.trim_end_matches(". "));
                if !question.several {
                    button.set_group(choices.first());
                }
                button.set_active(given.chosen.contains(&at));
                let (weak, several) = (Rc::downgrade(self), question.several);
                button.connect_toggled(move |button| {
                    if let Some(asker) = weak.upgrade() {
                        let on = button.is_active();
                        asker.change(|draft| draft.choose(at, on, several));
                    }
                });
                list.append(&button);
                choices.push(button);
            }
            self.page.append(&list);
        }
        let field = question.text.then(|| {
            let asks = match question.choices.is_empty() {
                true => "Your answer",
                false => "Something else, or more about it",
            };
            let field = input(asks);
            field.set_max_length(MOST_WRITTEN);
            field.set_text(&given.text);
            speak(&field, &format!("{asks}: {}", question.question));
            let weak = Rc::downgrade(self);
            field.connect_changed(move |field| {
                if let Some(asker) = weak.upgrade() {
                    asker.change(|draft| draft.here().text = field.text().into());
                }
            });
            let weak = Rc::downgrade(self);
            field.connect_activate(move |_| {
                if let Some(asker) = weak.upgrade() {
                    asker.go_on();
                }
            });
            self.page.append(&field);
            self.page.append(&label(
                "The agent reads what you write. Never put a password here.",
                &["hint"],
            ));
            field
        });
        self.field.replace(field);
        self.choices.replace(choices);
    }

    /// They changed the answer to the question they are at.
    fn change(&self, change: impl FnOnce(&mut Draft)) {
        let Some(id) = self.shown.borrow().as_ref().map(|asked| asked.id) else {
            return;
        };
        let mut drafts = self.drafts.borrow_mut();
        if let Some(draft) = drafts.get_mut(&id) {
            change(draft);
            self.closing.set(false);
            self.note_open(draft);
        }
    }

    fn note_open(&self, draft: &Draft) {
        let open = left_open(draft);
        self.open.set_visible(!open.is_empty());
        self.open.set_text(&open);
    }

    /// Puts the focus where the question is answered: on what is chosen, else on the first choice, else in
    /// the field.
    fn focus(&self) {
        let choices = self.choices.borrow();
        let chosen = choices.iter().find(|choice| choice.is_active());
        if let Some(choice) = chosen.or(choices.first()) {
            choice.grab_focus();
        } else if let Some(field) = &*self.field.borrow() {
            // Not all of it chosen: the next key would take its place.
            field.grab_focus_without_selecting();
            field.set_position(-1);
        }
    }

    /// Whether the card takes the `key` for itself, with those `held`.
    fn pressed(self: &Rc<Self>, key: gdk::Key, held: gdk::ModifierType) -> bool {
        let alt = held.contains(gdk::ModifierType::ALT_MASK);
        match key {
            gdk::Key::Escape => self.let_go(),
            gdk::Key::Left if alt => self.turn(Draft::back),
            gdk::Key::Right if alt => self.turn(Draft::next),
            gdk::Key::Return | gdk::Key::KP_Enter
                if self.choices.borrow().iter().any(|c| c.has_focus()) =>
            {
                self.go_on();
            }
            _ => return false,
        }
        true
    }

    /// Enter: to the next question, or sends after the last.
    fn go_on(self: &Rc<Self>) {
        let last = {
            let shown = self.shown.borrow();
            let id = shown.as_ref().map(|asked| asked.id);
            let drafts = self.drafts.borrow();
            id.and_then(|id| drafts.get(&id))
                .is_some_and(Draft::is_last)
        };
        if last {
            self.send();
        } else {
            self.turn(Draft::next);
        }
    }

    /// Sends all answers, unless this was in view for too short a time to be meant.
    fn send(&self) {
        if !self.is_armed() || self.turned.get().elapsed() < ARM {
            return;
        }
        let Some(id) = self.shown.borrow().as_ref().map(|asked| asked.id) else {
            return;
        };
        let answers = self.drafts.borrow().get(&id).map(Draft::sent);
        if let Some(answers) = answers
            && !self.answered.replace(true)
        {
            self.show_answered();
            watch::answer_questions(id, Some(answers), self.updates.clone());
        }
    }

    /// Closes the card without an answer: at once if nothing is answered, else with a second press.
    fn close(&self) {
        let Some(id) = self.shown.borrow().as_ref().map(|asked| asked.id) else {
            return;
        };
        if !self.is_armed() || self.answered.get() {
            return;
        }
        let begun = self.drafts.borrow().get(&id).is_some_and(Draft::is_begun);
        if begun && !self.closing.replace(true) {
            self.say_refused("Your answers aren't sent. Press Close again to leave without them.");
            return;
        }
        self.answered.set(true);
        self.show_answered();
        watch::answer_questions(id, None, self.updates.clone());
    }

    /// The daemon didn't take the answers to `id`: while it waits, they can be sent again.
    pub fn not_answered(&self, id: Id, error: &str) {
        if self
            .shown
            .borrow()
            .as_ref()
            .is_some_and(|asked| asked.id == id)
        {
            self.answered.set(false);
            self.show_answered();
            self.say_refused(&capitalized(error));
        }
    }

    fn show_answered(&self) {
        let on = !self.answered.get();
        self.page.set_sensitive(on);
        for each in [&self.skip, &self.next, &self.send] {
            each.set_sensitive(on);
        }
        self.say_refused("");
    }

    fn say_refused(&self, why: &str) {
        for refused in &self.refused {
            refused.set_text(why);
            refused.set_visible(!why.is_empty());
        }
    }
}

/// Which request the questions are for, and that `more` wait.
fn whose(asked: &Asked, more: usize) -> String {
    const LONGEST: usize = 60;
    let mut parts = Vec::new();
    if !asked.goal.is_empty() {
        let mut goal: String = asked.goal.chars().take(LONGEST).collect();
        if goal.len() < asked.goal.len() {
            goal = goal.trim_end().to_owned() + "…";
        }
        parts.push(format!("For “{goal}”"));
    }
    if more > 0 {
        parts.push(format!("{more} more waiting"));
    }
    parts.join(" · ")
}

fn card() -> gtk::Box {
    let card: gtk::Box = glib::Object::builder()
        .property("orientation", Orientation::Vertical)
        .property("spacing", 10)
        .property("accessible-role", gtk::AccessibleRole::AlertDialog)
        .build();
    card.add_css_class("approval-card");
    card.add_css_class("question-card");
    card
}

fn refusal() -> Label {
    let refused = label("", &["again"]);
    refused.set_visible(false);
    refused
}

/// What is there instead of a card that would be wider than the screen.
fn too_wide() -> (gtk::Box, Label, gtk::Button) {
    let card = card();
    card.append(&label("It doesn't fit on this screen", &["title"]));
    card.append(&label(
        "The agent asks something, and its card is wider than the screen. It may fit on a wider screen or \
         with smaller text.",
        &["why"],
    ));
    let refused = refusal();
    card.append(&refused);
    let actions = skyarch_ui::actions();
    actions.add_css_class("actions");
    let close = button("Close", Variant::Outline);
    actions.append(&close);
    card.append(&actions);
    (card, refused, close)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::nth;

    fn asked(id: u32, workspace: &str) -> Asked {
        Asked {
            id: nth(id),
            request: Some(nth(id)),
            workspace: workspace.into(),
            goal: "make a poster".into(),
            questions: vec![Question::default()],
        }
    }

    #[test]
    fn a_card_shows_on_the_workspace_of_its_chat_alone() {
        let waiting = [asked(1, "1"), asked(2, "2"), asked(3, "2")];
        let shown = |on, shown: Option<u32>| {
            choose(&waiting, on, shown.map(nth)).map(|asked| asked.id.number)
        };
        assert_eq!(shown("2", None), Some(2));
        assert_eq!(shown("2", Some(3)), Some(3), "it stays while it waits");
        assert_eq!(shown("1", Some(3)), Some(1));
        assert_eq!(shown("7", None), None);
        assert_eq!(shown("", None), Some(1), "nobody knows where they are");
    }

    #[test]
    fn answers_are_kept_while_they_go_back_and_forward() {
        let mut draft = Draft::new(3);
        draft.choose(1, true, false);
        draft.choose(0, true, false);
        draft.next();
        draft.choose(2, true, true);
        draft.choose(0, true, true);
        draft.choose(2, false, true);
        draft.choose(3, true, true);
        draft.here().text = " and a map ".into();
        draft.back();
        assert_eq!(draft.at, 0);
        assert_eq!(draft.here().chosen, BTreeSet::from([0]), "the last one");
        draft.back();
        assert_eq!(draft.at, 0, "nothing is before the first");
        draft.next();
        draft.next();
        draft.next();
        assert!(draft.is_last() && draft.at == 2);
        assert_eq!(
            draft.sent(),
            json!([
                { "chosen": [0], "text": "" },
                { "chosen": [0, 3], "text": "and a map" },
                { "chosen": [], "text": "" },
            ])
        );
    }

    #[test]
    fn a_skipped_question_loses_its_answer_and_can_be_answered_after_all() {
        let mut draft = Draft::new(2);
        draft.here().text = "blue".into();
        assert!(draft.is_begun());
        draft.skip();
        assert_eq!((draft.at, draft.open()), (1, vec![1, 2]));
        assert!(!draft.is_begun());
        draft.back();
        draft.choose(0, true, false);
        assert_eq!(draft.open(), [2]);
    }

    #[test]
    fn what_is_left_open_is_said_before_it_is_sent() {
        let mut draft = Draft::new(3);
        assert_eq!(left_open(&draft), "", "not at the last yet");
        draft.next();
        draft.next();
        assert!(left_open(&draft).starts_with("Nothing is answered"));
        draft.here().text = "yes".into();
        assert_eq!(
            left_open(&draft),
            "Questions 1 and 2 are not answered, and sent as skipped."
        );
        draft.answers[0].chosen.insert(0);
        assert_eq!(
            left_open(&draft),
            "Question 2 is not answered, and sent as skipped."
        );
        draft.answers[1].chosen.insert(0);
        assert_eq!(left_open(&draft), "");
        assert_eq!(left_open(&Draft::new(1)), "", "one alone needs no telling");
    }

    #[test]
    fn it_says_whose_it_is_and_how_many_more_wait() {
        assert_eq!(whose(&asked(1, "1"), 0), "For “make a poster”");
        assert_eq!(
            whose(&asked(1, "1"), 2),
            "For “make a poster” · 2 more waiting"
        );
    }
}
