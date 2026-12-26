//! The approval prompt: a card at the top of the screen, over every window, while an action of
//! the agent waits for the person's approval (the daemon's `Approvals` property). It waits until
//! they answer, or stop its request in the chat, which shows the same approval.
//!
//! It shows what the action is, on what, why it needs approval, and which request it is for; for a
//! key in a terminal, the command line it would run. Deny and Approve answer it with the pointer,
//! Super+N and Super+Y with the keyboard (Hyprland's bindings run `skyarch-shell --deny` and
//! `--approve`, which the agent's keys can't trigger). The card never takes the keyboard: the
//! agent's window keeps it, so the action lands where it was judged. The daemon refuses the
//! agent's own input on it besides.
//!
//! Several may wait, one per request, and the card shows one ([`choose`]): of the workspace the
//! person is on, the one waiting longest, and it says how many more there are. What waits on another
//! workspace is shown there, and here only marks that one in the bar; but what is no workspace's, and a
//! change that goes back by itself within seconds, shows wherever they are. It never changes to another by
//! itself while the one shown waits, but for the person going to another workspace, or such a change, which
//! can't wait its turn. However it changes, it takes no answer for a moment ([`ARM`]) from when it is laid out: a key
//! or click meant for what was there before answers nothing.
//!
//! For a command that surely only looks there is a third button, "Allow for this request", which spares the
//! person the others like it until the request ends. It is apart from the two, under the words that say
//! what it allows, and has no key: Super+Y approves the one command and no more.
//!
//! It is as high as what it says. On a small screen, or with large text, what the action would do
//! gets the height that the rest leaves, and scrolls. Where that is next to none, everything over the
//! buttons and the request it is for scrolls together: those are always on the screen ([`crate::fits`]).
//! On a narrow one the buttons go under each other. Text that can't be wrapped would make it wider than
//! the screen. The daemon writes such text out; should some come all the same, the card says that it
//! doesn't fit, and only a no answers it.
//!
//! A real one that takes the place of one to practise on says so, and takes no answer for longer: the
//! keys may be on their way to the other.
//!
//! On the live medium Super+Y, held, also has a disk erased. While the installer waits for that the
//! card stays away and takes no answer, and what waits comes back unanswered afterwards. An install
//! that it can't make room for has to go instead (`skyarch_setup::super_y`).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use async_channel::Sender;
use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Label, Orientation, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_setup::install1::Status;
use skyarch_setup::lesson::{MISTAKABLE, is_mistakable};
use skyarch_setup::super_y::Keys;

use crate::conversation::free_area;
use crate::cover::{APPROVAL, Going, Look, Over};
use crate::fits::{Laid, OnScreen, SideBySide, goes_on};
use crate::runs::Id;
use crate::shortcuts;
use crate::uptime;
use crate::watch::{self, Answer, Approval, Fact, Update};
use skyarch_ui::icon;

/// The card's width, in layout pixels.
const WIDTH: i32 = 460;
/// The least that what it would do is shown in when it scrolls by itself: a few lines.
const DETAIL_LEAST: i32 = 72;
/// The same of everything over the request it is for: a line or two.
const UPPER_LEAST: i32 = 44;
/// How high a script is that is read on the card, before it scrolls.
const SCRIPT_HEIGHT: i32 = 420;
/// What the button for that says, and then the one back.
const READ: &str = "Read the script";
const BACK: &str = "Back to what to know";
/// The button that allows more than the one thing.
const ALLOW: &str = "Allow for this request";
/// How much of the room for its shadow may be off the screen.
const SHADOW_OFF: i32 = 24;
/// What its shadow has beside it, on both sides together.
const SIDES: i32 = 64;
/// Its border and what is between that and the things it holds, likewise.
const EDGES: i32 = 34;
/// Between the things it holds.
const GAP: i32 = 10;
/// How long an approval must have been in view before it can be answered.
pub const ARM: Duration = Duration::from_millis(700);

/// How long after a change of the screens or of what bars and docks take the room is looked at again:
/// Hyprland may not know it at once.
const LOOK_AGAIN: Duration = Duration::from_secs(1);
/// The display Hyprland makes up while there is none.
const FALLBACK: &str = "FALLBACK";

/// How wide and high the free area is of the screen on this connector, or without one of the screen
/// that the card will come up on, if that is known.
pub type FreeArea = dyn Fn(Option<&str>) -> Option<(i32, i32)>;

/// See [`Prompt::connect_refused`].
type Refuse = Box<dyn Fn(bool)>;

/// See [`Prompt::connect_covered`].
type Uncover = Box<dyn Fn() -> Over>;

/// Hears whether something needs the screen for itself, and whether the card changed.
type Changed = Box<dyn Fn(bool, bool)>;

pub struct Prompt {
    window: ApplicationWindow,
    /// Has the card no larger than the screen.
    layout: OnScreen,
    /// Has its buttons in the width of the screen.
    answers: SideBySide,
    /// All it says and the buttons; and what is there instead when that would be too wide.
    cards: [gtk::Box; 2],
    /// Holds all that is over the request it is for.
    upper: gtk::ScrolledWindow,
    title: Label,
    action: Label,
    /// Why it is asked again.
    again: Label,
    detail: Detail,
    why: Label,
    /// What the button for the rest of the request allows, over that button; there only where it's offered.
    wider: gtk::Box,
    wider_text: Label,
    /// Holds the next two.
    below: gtk::Box,
    /// Which request it is for.
    whose: Label,
    /// How many more wait. Once it's there it stays while the same approval is shown: others that
    /// come and go mustn't move the buttons.
    more: Label,
    /// Why the daemon didn't take the answer, or why a yes doesn't count, on each of the cards.
    refused: [Label; 2],
    free_area: Box<FreeArea>,
    /// The free area it was last laid out for.
    area: Cell<Option<(i32, i32)>>,
    /// The room is looked at again soon.
    looking: Cell<bool>,
    /// Every approval waiting, oldest first, and the workspace the person is on.
    waiting: RefCell<Vec<Approval>>,
    workspace: RefCell<String>,
    /// The map of all workspaces is over the screen: the card waits until it has gone.
    aside: Cell<bool>,
    /// The approval the person went to from there, and the workspace, while they are on it.
    asked: RefCell<Option<(Id, String)>>,
    /// The approval shown, if any.
    shown: RefCell<Option<Approval>>,
    /// How it was last laid out; None before it was.
    laid: Cell<Option<Laid>>,
    /// Since when it has been laid out like that.
    since: Cell<Option<Instant>>,
    /// The same as the time since the machine started, for a key press.
    up_since: Cell<Duration>,
    /// When a practice card was last on the screen, and whether the one shown came up so soon after
    /// it that the person may take it for practice.
    practised: Cell<Option<Instant>>,
    mistakable: Cell<bool>,
    /// The answer to the one shown is on its way to the daemon.
    answered: Cell<bool>,
    /// Whose Super+Y is now: the approvals' or the installer's.
    keys: RefCell<Keys>,
    /// Cancels the install that waits for the keys.
    refuse: RefCell<Option<Refuse>>,
    /// Takes away what lies over the card.
    uncover: RefCell<Option<Uncover>>,
    /// It says that something stays over it.
    says_covered: Cell<bool>,
    going: Going,
    /// Told of each change what the other cards have to make room for ([`Prompt::connect_changed`]).
    changed: RefCell<Option<Changed>>,
    updates: Sender<Update>,
}

impl Prompt {
    pub fn new(app: &Application, updates: Sender<Update>) -> Rc<Prompt> {
        Prompt::on_screen(app, updates, free_area)
    }

    /// One on a screen whose free area is as large as `free_area` says of its connector, or of none
    /// before it's shown.
    pub fn on_screen(
        app: &Application,
        updates: Sender<Update>,
        free_area: impl Fn(Option<&str>) -> Option<(i32, i32)> + 'static,
    ) -> Rc<Prompt> {
        let window = ApplicationWindow::new(app);
        window.add_css_class("approval");
        window.set_title(Some("skyarch approval"));
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some(APPROVAL));
        window.set_anchor(Edge::Top, true);
        window.set_keyboard_mode(KeyboardMode::None);

        let card = card();
        let above = gtk::Box::new(Orientation::Vertical, GAP);
        let heading = gtk::Box::new(Orientation::Horizontal, 8);
        let dot = gtk::Box::new(Orientation::Horizontal, 0);
        dot.add_css_class("dot");
        dot.set_valign(Align::Center);
        heading.append(&dot);
        let title = label("", &["title"]);
        heading.append(&title);
        above.append(&heading);

        let action = label("", &["action"]);
        above.append(&action);
        let again = label("", &["again"]);
        above.append(&again);
        let detail = Detail::new(None);
        above.append(&detail.root);
        let why = label("", &["why"]);
        above.append(&why);
        let upper = gtk::ScrolledWindow::new();
        upper.add_css_class("upper");
        upper.set_child(Some(&above));
        card.append(&goes_on(&upper, &line_goes_on(), UPPER_LEAST, None));
        // Away from the others, which stay where they always are, and with no key.
        let wider = gtk::Box::new(Orientation::Vertical, 8);
        wider.add_css_class("wider");
        let wider_text = label("", &[]);
        wider.append(&wider_text);
        let allow = gtk::Button::with_label(ALLOW);
        allow.add_css_class("allow");
        allow.set_halign(Align::Start);
        allow.set_focusable(false);
        wider.append(&allow);
        card.append(&wider);
        let whose = label("", &["hint"]);
        let more = label("", &["hint"]);
        more.set_wrap(false);
        more.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let below = gtk::Box::new(Orientation::Vertical, 2);
        below.append(&whose);
        below.append(&more);
        card.append(&below);

        let refused = refusal();
        card.append(&refused);

        let answers = SideBySide::new();
        let actions = gtk::Box::new(Orientation::Horizontal, 0);
        actions.set_layout_manager(Some(answers.clone()));
        actions.add_css_class("actions");
        let deny = button("Deny", "lucide-x-symbolic", "deny", "deny");
        actions.append(&deny);
        let approve = button("Approve", "lucide-check-symbolic", "approve", "approve");
        actions.append(&approve);
        card.append(&actions);
        let (too_wide, refused_unseen, deny_unseen) = too_wide();

        let prompt = Rc::new_cyclic(|prompt: &Weak<Prompt>| {
            let prompt = prompt.clone();
            let layout = OnScreen::new(move |laid| {
                if let Some(prompt) = prompt.upgrade() {
                    prompt.laid_out(laid);
                }
            });
            let root = gtk::Box::new(Orientation::Vertical, 0);
            root.set_layout_manager(Some(layout.clone()));
            root.append(&card);
            root.append(&too_wide);
            window.set_child(Some(&root));
            Prompt {
                layout,
                answers,
                cards: [card, too_wide],
                window,
                upper,
                title,
                action,
                again,
                detail,
                why,
                wider,
                wider_text,
                below,
                whose,
                more,
                refused: [refused, refused_unseen],
                free_area: Box::new(free_area),
                area: Cell::default(),
                looking: Cell::default(),
                waiting: RefCell::default(),
                workspace: RefCell::new(watch::workspace_now().unwrap_or_default()),
                aside: Cell::default(),
                asked: RefCell::default(),
                shown: RefCell::default(),
                laid: Cell::default(),
                since: Cell::default(),
                up_since: Cell::new(Duration::MAX),
                practised: Cell::default(),
                mistakable: Cell::default(),
                answered: Cell::default(),
                keys: RefCell::default(),
                refuse: RefCell::default(),
                uncover: RefCell::default(),
                says_covered: Cell::default(),
                going: Going::default(),
                changed: RefCell::default(),
                updates,
            }
        });
        for (button, approves) in [(deny, false), (deny_unseen, false), (approve, true)] {
            let weak = Rc::downgrade(&prompt);
            button.connect_clicked(move |_| {
                if let Some(prompt) = weak.upgrade() {
                    prompt.decide(approves, "pointer");
                }
            });
        }
        allow.connect_clicked({
            let prompt = Rc::downgrade(&prompt);
            move |_| {
                if let Some(prompt) = prompt.upgrade() {
                    prompt.answer(Answer::Wider, "pointer");
                }
            }
        });
        follow_screens(&prompt);
        prompt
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

    /// The approvals waiting, oldest first: shows one, or hides the card when there is none.
    pub fn show(&self, waiting: &[Approval]) {
        *self.waiting.borrow_mut() = waiting.to_vec();
        self.update();
    }

    /// The person is on `workspace` now: what waits there comes first.
    pub fn show_workspace(&self, workspace: &str) {
        if *self.workspace.borrow() == workspace {
            return;
        }
        *self.workspace.borrow_mut() = workspace.to_owned();
        self.asked
            .borrow_mut()
            .take_if(|(_, there)| there != workspace);
        self.update();
    }

    /// The card goes while something is over the whole screen (`aside`), and comes back after, unanswered.
    pub fn set_aside(&self, aside: bool) {
        if self.aside.replace(aside) != aside {
            self.update();
        }
    }

    /// The person goes to `workspace` for what `request` waits for: the card shows that.
    pub fn bring(&self, request: Id, workspace: String) {
        let asked = {
            let waiting = self.waiting.borrow();
            let its = waiting.iter().find(|a| a.request == Some(request));
            its.map(|approval| approval.id)
        };
        *self.asked.borrow_mut() = asked.map(|id| (id, workspace));
        self.update();
    }

    /// Calls `refuse` when an install has to be cancelled, since the keys are the approvals': again
    /// with each change until it is gone, and with whether this is the first time.
    pub fn connect_refused(&self, refuse: impl Fn(bool) + 'static) {
        *self.refuse.borrow_mut() = Some(Box::new(refuse));
    }

    /// Calls `changed` with whether something needs the screen for itself (the installer waits for
    /// the keys, or a card to practise on is up), and whether this card is another one now.
    pub fn connect_changed(&self, changed: impl Fn(bool, bool) + 'static) {
        *self.changed.borrow_mut() = Some(Box::new(changed));
    }

    /// Calls `uncover` at a yes: it takes away what else of the shell lies over the card, and says
    /// whether something did. Then the yes was for something the person couldn't see, and doesn't count.
    /// What can't be taken away the card tells of.
    pub fn connect_covered(&self, uncover: impl Fn() -> Over + 'static) {
        *self.uncover.borrow_mut() = Some(Box::new(uncover));
    }

    fn was_covered(&self) -> bool {
        let over = self.uncover.borrow().as_ref().map(|look| look());
        match over.unwrap_or(Over::Nothing) {
            Over::Nothing => {
                self.no_longer_covered();
                return false;
            }
            Over::Cleared => self.uncovered(),
            Over::Stays(why) => {
                self.uncovered();
                self.refuse_with(why);
                self.says_covered.set(true);
            }
        }
        true
    }

    /// Takes away the words that something stays over it.
    fn no_longer_covered(&self) {
        if self.says_covered.take() {
            for refused in &self.refused {
                refused.set_visible(false);
            }
        }
    }

    /// Calls `came` whenever the card has come up: it is over what was there.
    pub fn connect_came(&self, came: impl Fn() + 'static) {
        self.window.connect_map(move |_| came());
    }

    /// Whether it is on the screen.
    pub fn is_up(&self) -> bool {
        self.window.is_mapped()
    }

    /// Who is told that the card goes.
    pub fn going(&self) -> &Going {
        &self.going
    }

    /// Whether some of what `look` is at is under the card.
    pub fn is_over(&self, look: &Look) -> bool {
        let mut cards = self.cards.iter().filter(|card| card.is_mapped());
        cards.any(|card| look.is_under(&self.window, card))
    }

    fn goes(&self) {
        for card in self.cards.iter().filter(|card| card.is_mapped()) {
            self.going.tell(&self.window, card);
        }
        self.window.set_visible(false);
    }

    /// How an install stands, on the live medium, and whether this shell asked for it; None when
    /// that can't be told.
    pub fn show_install(self: &Rc<Self>, status: Option<&Status>, ours: bool) {
        let now = uptime::now().unwrap_or_default();
        self.keys.borrow_mut().told(status, ours, now);
        self.share_keys();
        let wait = self.keys.borrow().free_in(now);
        if !wait.is_zero() {
            let this = Rc::downgrade(self);
            // The clock it is measured by counts in hundredths.
            glib::timeout_add_local_once(wait + Duration::from_millis(20), move || {
                if let Some(this) = this.upgrade() {
                    this.share_keys();
                }
            });
        }
    }

    /// Shows or hides the card, whichever the installer leaves room for, and sends an install away
    /// that would take the card's keys.
    fn share_keys(&self) {
        let now = uptime::now().unwrap_or_default();
        let has_to_go = self.keys.borrow().has_to_go(now);
        if has_to_go && let Some(refuse) = self.refuse.borrow().as_ref() {
            let news = self.keys.borrow_mut().is_news();
            refuse(news);
        }
        self.update();
    }

    fn update(&self) {
        let waiting = self.waiting.borrow();
        let shown = self.shown.borrow().as_ref().map(|a| a.id);
        let free = {
            let now = uptime::now().unwrap_or_default();
            self.keys.borrow().are_free(now)
        };
        let asked = self.asked.borrow().as_ref().map(|(id, _)| *id);
        let next = if free && !self.aside.get() {
            choose(&waiting, &self.workspace.borrow(), shown, asked)
        } else {
            None
        };
        if let Some(approval) = next {
            let more = others(&waiting, approval);
            let whose = whose(approval);
            self.whose.set_visible(!whose.is_empty());
            self.whose.set_text(&whose);
            let same = Some(approval.id) == shown && self.more.get_visible();
            self.more.set_visible(more > 0 || same);
            self.more.set_text(&waiting_too(more));
            self.below
                .set_visible(self.whose.get_visible() || self.more.get_visible());
        }
        let same = self.shown.borrow().as_ref() == next;
        if let Some(changed) = self.changed.borrow().as_ref() {
            let practice = next.is_some_and(|a| a.practice);
            changed(!free || practice || self.aside.get(), !same);
        }
        if same {
            return;
        }
        let before = self.shown.replace(next.cloned());
        if before.is_some_and(|a| a.practice) {
            self.practised.set(Some(Instant::now()));
        }
        let practised = self.practised.get().map(|gone| gone.elapsed());
        self.mistakable
            .set(next.is_some_and(|a| !a.practice) && is_mistakable(practised));
        self.unsettle();
        self.answered.set(false);
        self.says_covered.set(false);
        for refused in &self.refused {
            refused.set_visible(false);
        }
        let Some(approval) = next else {
            self.goes();
            return;
        };
        self.title.set_text(if approval.practice {
            "Practice · nothing happens"
        } else if self.mistakable.get() {
            "This one is real, not practice"
        } else if approval.tier >= 2 {
            "Needs your approval · by hand"
        } else {
            "Needs your approval"
        });
        self.action.set_text(&said(approval));
        self.again
            .set_text(&asked_again(approval).unwrap_or_default());
        self.again.set_visible(!approval.again.is_empty());
        self.detail.show(approval);
        self.why.set_text(&capitalized(&approval.why));
        self.wider.set_visible(!approval.wider.is_empty());
        self.wider_text.set_text(&approval.wider);
        self.window
            .update_property(&[gtk::accessible::Property::Label(&format!(
                "{}: {}",
                if approval.practice {
                    "Practice"
                } else if self.mistakable.get() {
                    "This one is real, not practice"
                } else {
                    "Needs your approval"
                },
                self.action.text()
            ))]);
        self.upper.vadjustment().set_value(0.0);
        self.come_up();
    }

    /// Shows the card, unless there is no screen: it comes up with the next one.
    fn come_up(&self) {
        if has_screen() {
            self.fit();
            self.window.present();
        }
    }

    /// Nobody has seen the card as it will be: nothing answers it until it's laid out.
    fn unsettle(&self) {
        self.laid.set(None);
        self.since.set(None);
        self.up_since.set(Duration::MAX);
    }

    fn free(&self) -> Option<(i32, i32)> {
        (self.free_area)(self.screen().as_deref()).or_else(smallest_screen)
    }

    /// Has the card laid out for the screen it is on.
    fn fit(&self) {
        if self.shown.borrow().is_none() {
            return;
        }
        let area = self.free();
        self.area.set(area);
        // A screen narrower than the card has it as narrow as what is in it.
        let width = area.map_or(WIDTH, |(width, _)| (width - SIDES).clamp(1, WIDTH));
        for card in &self.cards {
            card.set_size_request(width, -1);
        }
        self.answers
            .set_room(area.map(|(width, _)| width - SIDES - EDGES));
        let room = area.map(|(width, height)| (width, height + SHADOW_OFF));
        self.layout.set_room(room);
        self.shrink();
    }

    /// A bar or dock may have come or gone: fits the card if it has more or less room then, now and
    /// a moment later.
    pub fn room_changed(self: &Rc<Self>) {
        let look = |prompt: &Prompt| {
            if prompt.shown.borrow().is_some() && prompt.free() != prompt.area.get() {
                prompt.fit();
            }
        };
        look(self);
        if !self.looking.replace(true) {
            let prompt = Rc::downgrade(self);
            glib::timeout_add_local_once(LOOK_AGAIN, move || {
                if let Some(prompt) = prompt.upgrade() {
                    prompt.looking.set(false);
                    look(&prompt);
                }
            });
        }
    }

    /// The screens changed. The compositor closes the card with the screen it was on, if one is
    /// `gone`, and GTK doesn't say so: it comes up anew.
    fn screens_changed(self: &Rc<Self>, gone: bool) {
        self.unsettle();
        if gone || !has_screen() {
            self.window.set_visible(false);
        }
        if self.shown.borrow().is_some() {
            self.come_up();
        }
        self.room_changed();
    }

    /// Has the window as small as what it shows can be, which is what [`OnScreen`] wants. By itself
    /// a layer window keeps the size of its largest content.
    fn shrink(&self) {
        self.window.set_default_size(1, 1);
    }

    /// The card was laid out. From now on it is in view, unless it was just the same before.
    fn laid_out(self: &Rc<Self>, laid: Laid) {
        if self.shown.borrow().is_none() || !has_screen() {
            return;
        }
        if self.laid.replace(Some(laid)) == Some(laid) {
            return;
        }
        self.comes_in_view();
        if laid.height > laid.wanted {
            // What it shows got shorter. Not during the layout, which would lose it.
            let prompt = Rc::downgrade(self);
            glib::idle_add_local_once(move || {
                if let Some(prompt) = prompt.upgrade() {
                    prompt.shrink();
                }
            });
        }
    }

    fn comes_in_view(&self) {
        self.since.set(Some(Instant::now()));
        // Not known: no key press is late enough.
        self.up_since.set(uptime::now().unwrap_or(Duration::MAX));
    }

    /// What was over it is gone: nobody could read it until now.
    pub fn uncovered(&self) {
        self.no_longer_covered();
        if self.since.get().is_some() {
            self.comes_in_view();
        }
    }

    /// Since when the approval shown has been laid out as it is; None before.
    #[cfg(test)]
    pub fn since(&self) -> Option<Instant> {
        self.since.get()
    }

    /// The connector of the screen it is on; None while it's on none.
    fn screen(&self) -> Option<glib::GString> {
        let window = &self.window;
        let surface = window.surface().filter(|_| window.is_mapped())?;
        let screen = surface.display().monitor_at_surface(&surface)?;
        screen.connector()
    }

    /// How long the one shown has to be in view before it takes an answer.
    fn arm(&self) -> Duration {
        if self.mistakable.get() {
            MISTAKABLE
        } else {
            ARM
        }
    }

    /// Whether an answer to the one shown is on its way.
    #[cfg(test)]
    pub fn is_answered(&self) -> bool {
        self.answered.get()
    }

    /// Answers the approval shown, if any, once it has been in view for a moment: `via` is
    /// `pointer` or `key`. One that the card can't show, or that something lies over, takes no yes: a
    /// button can be in view where the words aren't.
    pub fn decide(&self, approve: bool, via: &'static str) {
        self.answer(if approve { Answer::Yes } else { Answer::No }, via);
    }

    fn answer(&self, answer: Answer, via: &'static str) {
        let approve = answer != Answer::No;
        let Some(id) = self.shown.borrow().as_ref().map(|a| a.id) else {
            return;
        };
        if approve && self.was_covered() {
            return;
        }
        let whole = self.laid.get().is_some_and(|laid| laid.first);
        if (approve && !whole) || !has_screen() {
            return;
        }
        let seen = self.since.get().map(|since| since.elapsed());
        if seen.is_none_or(|seen| seen < self.arm()) || self.answered.replace(true) {
            return;
        }
        watch::decide(id, answer, via, Some(self.updates.clone()));
    }

    /// The person `pressed` a key to answer, that long after the machine started: an answer only if
    /// the approval shown now had been in view for a moment then.
    pub fn press(&self, approve: bool, pressed: Duration) {
        // Whenever it was pressed: what is over the card goes.
        if approve && self.shown.borrow().is_some() && self.was_covered() {
            return;
        }
        if self.keys.borrow().may_answer(pressed)
            && in_view(self.up_since.get(), pressed, self.arm())
        {
            self.decide(approve, "key");
        }
    }

    /// The daemon didn't take the answer to approval `id`: while it waits, it can be answered
    /// again.
    pub fn not_decided(&self, id: Id, error: &str) {
        if self.shown.borrow().as_ref().is_some_and(|a| a.id == id) {
            self.answered.set(false);
            self.says_covered.set(false);
            self.refuse_with(&capitalized(error));
        }
    }

    fn refuse_with(&self, why: &str) {
        for refused in &self.refused {
            refused.set_text(why);
            refused.set_visible(true);
        }
    }
}

/// Fits the card again when a screen comes, goes or gets another size.
fn follow_screens(prompt: &Rc<Prompt>) {
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    let fit_soon = {
        let prompt = Rc::downgrade(prompt);
        move |gone: bool| {
            // At once: a key may come before the rest.
            if let Some(prompt) = prompt.upgrade() {
                prompt.unsettle();
            }
            let prompt = prompt.clone();
            glib::idle_add_local_once(move || {
                if let Some(prompt) = prompt.upgrade() {
                    prompt.screens_changed(gone);
                }
            });
        }
    };
    let follow = {
        let fit_soon = fit_soon.clone();
        move |screens: &gtk::gio::ListModel, at: u32, count: u32| {
            for at in at..at + count {
                if let Some(screen) = screens.item(at).and_downcast::<gtk::gdk::Monitor>() {
                    let fit_soon = fit_soon.clone();
                    screen.connect_geometry_notify(move |_| fit_soon(false));
                }
            }
        }
    };
    let screens = display.monitors();
    follow(&screens, 0, screens.n_items());
    screens.connect_items_changed(move |screens, at, went, came| {
        follow(screens, at, came);
        fit_soon(went > 0);
    });
}

/// The screens there are.
fn screens() -> Vec<gtk::gdk::Monitor> {
    let Some(display) = gtk::gdk::Display::default() else {
        return Vec::new();
    };
    let screens = display.monitors();
    let real = |screen: &gtk::gdk::Monitor| screen.connector().is_none_or(|name| name != FALLBACK);
    screens.iter().flatten().filter(real).collect()
}

fn has_screen() -> bool {
    !screens().is_empty()
}

/// The least width and height of the screens, for when Hyprland doesn't say how much of which one is
/// free: less what a bar may take.
fn smallest_screen() -> Option<(i32, i32)> {
    const BARS: i32 = 64;
    let sizes: Vec<_> = screens().iter().map(|screen| screen.geometry()).collect();
    let width = sizes.iter().map(|size| size.width()).min()?;
    let height = sizes.iter().map(|size| size.height()).min()?;
    Some((width - BARS, height - BARS))
}

/// An empty card.
fn card() -> gtk::Box {
    let card: gtk::Box = glib::Object::builder()
        .property("orientation", Orientation::Vertical)
        .property("spacing", GAP)
        .property("accessible-role", gtk::AccessibleRole::AlertDialog)
        .build();
    card.add_css_class("approval-card");
    card
}

/// A card's line for why the daemon didn't take the answer.
fn refusal() -> Label {
    let refused = label("", &["hint"]);
    refused.set_visible(false);
    refused
}

/// What is there instead of a card that would be wider than the screen, with its [`refusal`] and its
/// button Deny.
fn too_wide() -> (gtk::Box, Label, gtk::Button) {
    let card = card();
    card.add_css_class("too-wide");
    card.append(&label("It doesn't fit on this screen", &["title"]));
    card.append(&label("So it can't be approved here", &["action"]));
    card.append(&label(
        "Text that can't be wrapped, or very large text, makes the card wider than the screen. Only a \
         no can answer it. It may fit on a wider screen or with smaller text.",
        &["why"],
    ));
    let refused = refusal();
    card.append(&refused);
    let actions = gtk::Box::new(Orientation::Horizontal, 8);
    actions.add_css_class("actions");
    actions.set_halign(Align::End);
    let deny = button("Deny", "lucide-x-symbolic", "deny", "deny");
    actions.append(&deny);
    card.append(&actions);
    (card, refused, deny)
}

/// Whether what came up at `since` had been in view for as long as `arm` when a key was `pressed`.
fn in_view(since: Duration, pressed: Duration, arm: Duration) -> bool {
    pressed.checked_sub(since).is_some_and(|seen| seen >= arm)
}

/// How many wait besides the one `shown`. One to practise on isn't anybody's.
fn others(waiting: &[Approval], shown: &Approval) -> usize {
    let real = waiting.iter().filter(|a| !a.practice);
    real.filter(|a| a.id != shown.id).count()
}

/// Which of the approvals `waiting` (oldest first) the card shows, `shown` being the one it does.
/// One that waits only a short while goes first, wherever the person is; then the one they `asked` for on the
/// map. Of the others only those of their `workspace` count, and those of none: the one shown stays while it
/// waits, then comes the oldest. While it isn't known where they are, all count, or one could wait unseen. One
/// to practise on gives way to any real one.
fn choose<'a>(
    waiting: &'a [Approval],
    workspace: &str,
    shown: Option<Id>,
    asked: Option<Id>,
) -> Option<&'a Approval> {
    let practice = !waiting
        .iter()
        .any(|a| !a.practice && (a.timed || Some(a.id) == asked || is_here(a, workspace)));
    let waiting = || waiting.iter().filter(move |a| practice == a.practice);
    let one = |id: Option<Id>| waiting().find(move |a| Some(a.id) == id);
    let here = || waiting().filter(|a| is_here(a, workspace));
    one(shown)
        .filter(|a| a.timed)
        .or_else(|| waiting().find(|a| a.timed))
        .or_else(|| one(asked))
        .or_else(|| here().find(|a| Some(a.id) == shown))
        .or_else(|| here().next())
}

/// Whether an approval is to be seen on `workspace`, empty when that isn't known.
fn is_here(approval: &Approval, workspace: &str) -> bool {
    workspace.is_empty() || approval.workspace.is_empty() || approval.workspace == workspace
}

/// The action and what it is done to: `Press Enter · kitty`.
pub fn said(approval: &Approval) -> String {
    if approval.target.is_empty() {
        approval.action.clone()
    } else {
        format!("{} · {}", approval.action, approval.target)
    }
}

/// Why the person sees it a second time: what changed since they approved it.
pub fn asked_again(approval: &Approval) -> Option<String> {
    (!approval.again.is_empty()).then(|| format!("Asked again: {}.", approval.again))
}

/// That `more` wait.
fn waiting_too(more: usize) -> String {
    match more {
        0 => String::new(),
        more => format!("{more} more waiting"),
    }
}

/// Which request an approval is for.
fn whose(approval: &Approval) -> String {
    let mut parts = Vec::new();
    if !approval.goal.is_empty() {
        let mut goal: String = approval.goal.chars().take(60).collect();
        if goal.len() < approval.goal.len() {
            goal = goal.trim_end().to_owned() + "…";
        }
        parts.push(format!("For “{goal}”"));
    }
    if !approval.workspace.is_empty() {
        parts.push(format!("workspace {}", approval.workspace));
    }
    parts.join(" · ")
}

pub fn label(text: &str, classes: &[&str]) -> Label {
    let label = Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    for class in classes {
        label.add_css_class(class);
    }
    label
}

/// The line of a [`goes_on`].
fn line_goes_on() -> Label {
    label("It goes on: scroll to see all of it.", &["more"])
}

/// What an action would do (a command line), or what to know before approving it, a line each, in a
/// box: where there isn't the height for it, it scrolls, and a line under it says that it goes on.
/// Where a script would run, a button has that in the box's place, to read, and the box back again.
/// The card and the chat show it alike.
pub struct Detail {
    pub root: gtk::Box,
    /// The text and the facts: one of them is shown.
    text: Label,
    facts: gtk::Box,
    /// The command that would run, over the facts.
    line: Label,
    scroller: gtk::ScrolledWindow,
    /// The script to read, and the button for it, which isn't there without one.
    script: gtk::TextView,
    reads: gtk::ToggleButton,
}

impl Detail {
    /// One that is no higher than `most`, wherever it is.
    pub fn new(most: Option<i32>) -> Detail {
        let text = label("", &["detail"]);
        let facts = gtk::Box::new(Orientation::Vertical, 6);
        facts.add_css_class("facts");
        let line = label("", &["line"]);
        let content = gtk::Box::new(Orientation::Vertical, 0);
        content.append(&line);
        content.append(&text);
        content.append(&facts);
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("command");
        scroller.set_overflow(gtk::Overflow::Hidden);
        scroller.set_child(Some(&content));
        let said = goes_on(&scroller, &line_goes_on(), DETAIL_LEAST, most);
        let script = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .focusable(false)
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .build();
        script.update_property(&[gtk::accessible::Property::Label("The script")]);
        let page = gtk::ScrolledWindow::new();
        page.add_css_class("script");
        page.set_overflow(gtk::Overflow::Hidden);
        page.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        // The bar shows all the time that there is more.
        page.set_overlay_scrolling(false);
        page.set_propagate_natural_height(true);
        page.set_min_content_height(DETAIL_LEAST);
        page.set_max_content_height(most.unwrap_or(SCRIPT_HEIGHT));
        page.set_child(Some(&script));
        page.set_visible(false);
        let reads = gtk::ToggleButton::with_label(READ);
        reads.add_css_class("reads");
        reads.set_halign(Align::Start);
        reads.set_focusable(false);
        reads.connect_toggled({
            let (said, page) = (said.clone(), page.clone());
            move |reads| {
                let reading = reads.is_active();
                reads.set_label(if reading { BACK } else { READ });
                said.set_visible(!reading);
                page.set_visible(reading);
            }
        });
        let root = gtk::Box::new(Orientation::Vertical, 6);
        root.append(&said);
        root.append(&page);
        root.append(&reads);
        Detail {
            root,
            text,
            facts,
            line,
            scroller,
            script,
            reads,
        }
    }

    /// Shows what `approval` has to say from its start; nothing when it says nothing.
    pub fn show(&self, approval: &Approval) {
        self.set(&approval.facts, &approval.detail);
        self.script.buffer().set_text(&approval.script);
        self.reads.set_visible(!approval.script.is_empty());
        self.line.set_text(&approval.command);
        self.line.set_visible(!approval.command.is_empty());
    }

    /// Shows `facts`, or `text` when there are none.
    pub fn set(&self, facts: &[Fact], text: &str) {
        while let Some(child) = self.facts.first_child() {
            self.facts.remove(&child);
        }
        for fact in facts {
            self.facts.append(&fact_row(fact));
        }
        let some = !facts.is_empty();
        self.facts.set_visible(some);
        self.line.set_visible(false);
        self.text.set_text(text);
        self.text.set_visible(!some);
        self.root.set_visible(some || !text.is_empty());
        self.scroller.vadjustment().set_value(0.0);
        self.reads.set_active(false);
        self.reads.set_visible(false);
    }
}

/// A fact: the icon of what it is about, and the words, set apart when they ask for care.
fn fact_row(fact: &Fact) -> gtk::Box {
    let row = gtk::Box::new(Orientation::Horizontal, 8);
    row.add_css_class("fact");
    if fact.care {
        row.add_css_class("care");
    }
    let mark = icon(fact_icon(fact));
    mark.add_css_class("mark");
    mark.set_valign(Align::Start);
    row.append(&mark);
    let text = label(&fact.text, &[]);
    text.set_hexpand(true);
    row.append(&text);
    row
}

fn fact_icon(fact: &Fact) -> &'static str {
    if fact.care {
        return "lucide-triangle-alert-symbolic";
    }
    match fact.about.as_str() {
        "source" | "service" | "with" => "lucide-package-symbolic",
        "upgrade" => "lucide-arrow-up-symbolic",
        "held" => "lucide-pin-symbolic",
        "password" => "lucide-lock-symbolic",
        "program" => "lucide-layout-grid-symbolic",
        "verified" => "lucide-badge-check-symbolic",
        "publisher" => "lucide-user-symbolic",
        "license" => "lucide-scale-symbolic",
        "command" => "lucide-terminal-symbolic",
        "script" => "lucide-file-text-symbolic",
        "size" => "lucide-download-symbolic",
        "access" => "lucide-shield-symbolic",
        "data" => "lucide-folder-open-symbolic",
        "removed" => "lucide-trash-2-symbolic",
        "reason" => "lucide-bot-symbolic",
        "time" => "lucide-clock-symbolic",
        _ => "lucide-circle-small-symbolic",
    }
}

/// A button to answer with, and on it the keys of the `shortcut` that does the same.
fn button(text: &str, icon_name: &str, class: &str, shortcut: &'static str) -> gtk::Button {
    let content = gtk::Box::new(Orientation::Horizontal, 6);
    content.append(&icon(icon_name));
    content.append(&Label::new(Some(text)));
    let cap = Label::new(None);
    shortcuts::follow(&cap, move |cap| {
        let keys = shortcuts::said(shortcut);
        cap.set_text(&keys.clone().unwrap_or_default());
        cap.set_visible(keys.is_some());
    });
    cap.add_css_class("key");
    cap.set_valign(Align::Center);
    content.append(&cap);
    let button = gtk::Button::new();
    button.update_property(&[gtk::accessible::Property::Label(text)]);
    shortcuts::follow(&button, move |button| {
        let keys = shortcuts::accessible(shortcut);
        button.update_property(&[gtk::accessible::Property::KeyShortcuts(&keys)]);
    });
    button.set_child(Some(&content));
    button.add_css_class(class);
    button.set_focus_on_click(false);
    button
}

pub fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::nth;

    fn approval(id: u32, workspace: &str) -> Approval {
        Approval {
            id: nth(id),
            tier: 1,
            action: "Press Enter".into(),
            target: "kitty".into(),
            why: "running a command in a terminal".into(),
            detail: String::new(),
            facts: Vec::new(),
            script: String::new(),
            command: String::new(),
            wider: String::new(),
            again: String::new(),
            request: Some(nth(id)),
            workspace: workspace.into(),
            goal: "run the tests".into(),
            timed: false,
            practice: false,
        }
    }

    fn chosen(waiting: &[Approval], on: &str, shown: Option<u32>) -> Option<u32> {
        choose(waiting, on, shown.map(nth), None).map(|a| a.id.number)
    }

    #[test]
    fn a_workspace_shows_its_own_and_no_others() {
        let waiting = [approval(1, "1"), approval(2, "2"), approval(3, "2")];
        assert_eq!(chosen(&waiting, "2", None), Some(2));
        assert_eq!(chosen(&waiting, "7", None), None);
        assert_eq!(chosen(&[], "1", Some(1)), None);
        // It still says how many wait in all.
        assert_eq!(others(&waiting, &waiting[1]), 2);
    }

    #[test]
    fn what_is_no_workspaces_shows_on_each() {
        let waiting = [approval(1, "1"), approval(2, "")];
        assert_eq!(chosen(&waiting, "7", None), Some(2));
        assert_eq!(chosen(&waiting, "7", Some(2)), Some(2));
    }

    #[test]
    fn all_show_while_it_isnt_known_where_the_person_is() {
        let waiting = [approval(1, "1"), approval(2, "2")];
        assert_eq!(chosen(&waiting, "", None), Some(1));
        assert_eq!(chosen(&waiting, "", Some(2)), Some(2));
    }

    #[test]
    fn a_new_one_never_takes_the_place_of_the_one_shown() {
        let waiting = [approval(1, "2"), approval(2, "2"), approval(3, "")];
        assert_eq!(chosen(&waiting, "2", Some(2)), Some(2));
        assert_eq!(chosen(&waiting, "2", Some(3)), Some(3));
        // Answered, the oldest is next.
        assert_eq!(chosen(&waiting[..2], "2", Some(3)), Some(1));
    }

    #[test]
    fn going_to_a_workspace_shows_what_waits_there() {
        let waiting = [approval(1, "1"), approval(2, "2"), approval(3, "2")];
        assert_eq!(chosen(&waiting, "2", Some(1)), Some(2));
        assert_eq!(chosen(&waiting, "2", Some(3)), Some(3), "theirs already");
        assert_eq!(chosen(&waiting, "7", Some(2)), None, "nothing there");
        assert_eq!(chosen(&waiting, "1", None), Some(1), "and back");
    }

    #[test]
    fn the_one_asked_for_on_the_map_comes_first_until_it_is_answered() {
        let waiting = [approval(1, "1"), approval(2, "1"), approval(3, "2")];
        let next = |waiting: &[Approval], shown| {
            choose(waiting, "2", Some(nth(shown)), Some(nth(2))).map(|a| a.id)
        };
        // It was asked on another workspace than the one its agent works on, where the person comes now.
        assert_eq!(next(&waiting, 1), Some(nth(2)));
        assert_eq!(next(&waiting, 3), Some(nth(2)));
        let answered = [waiting[0].clone(), waiting[2].clone()];
        assert_eq!(next(&answered, 2), Some(nth(3)));
    }

    #[test]
    fn one_that_goes_back_by_itself_cant_wait_its_turn() {
        let mut waiting = [approval(1, "1"), approval(2, "2")];
        waiting[1].timed = true;
        for on in ["1", "7"] {
            assert_eq!(chosen(&waiting, on, Some(1)), Some(2));
        }
        // The other goes on waiting meanwhile, and is counted.
        assert_eq!(others(&waiting, &waiting[1]), 1);
        assert_eq!(others(&waiting, &waiting[0]), 1);
        assert_eq!(chosen(&waiting[..1], "1", Some(2)), Some(1));
    }

    #[test]
    fn a_practice_card_gives_way_to_a_real_one() {
        let mut waiting = [approval(1, ""), approval(2, "2")];
        waiting[0].practice = true;
        assert_eq!(chosen(&waiting[..1], "1", None), Some(1));
        assert_eq!(chosen(&waiting, "2", Some(1)), Some(2));
        // That one isn't to be seen here.
        assert_eq!(chosen(&waiting, "1", Some(1)), Some(1));
    }

    #[test]
    fn a_key_pressed_for_the_card_before_answers_nothing() {
        let up = Duration::from_secs(5000);
        let in_view = |since, pressed| in_view(since, pressed, ARM);
        assert!(in_view(up, up + ARM));
        assert!(!in_view(up, up + ARM / 2));
        // Pressed before this one came up, however late it arrives.
        assert!(!in_view(up, up - Duration::from_secs(1)));
        assert!(!in_view(Duration::MAX, up));
    }

    #[test]
    fn the_card_says_whose_it_is_and_that_more_wait() {
        assert_eq!(
            whose(&approval(1, "2")),
            "For “run the tests” · workspace 2"
        );
        assert_eq!(waiting_too(2), "2 more waiting");
        assert_eq!(waiting_too(0), "");
        let mut outside = approval(1, "");
        outside.goal.clear();
        assert_eq!(whose(&outside), "");
        assert_eq!(said(&outside), "Press Enter · kitty");
        assert_eq!(asked_again(&outside), None);
        outside.again = "the title is now “b”, it was “a”".into();
        assert_eq!(
            asked_again(&outside).unwrap(),
            "Asked again: the title is now “b”, it was “a”."
        );
    }
}
