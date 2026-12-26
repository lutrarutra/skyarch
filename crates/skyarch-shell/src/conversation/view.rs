//! What shows a chat, whatever holds it (the floating card or a pinned window): the transcript of
//! requests with the agent's steps and answers as they come, and the field to ask in. A view
//! shows one chat at a time and follows its changes; the card switches it to another chat. Also
//! the model chip both headers carry: the chat's agent and the model.
//!
//! In the card the view is compact: as tall as what it shows, the transcript hidden while the
//! chat is empty, and the quick search (`quick`) under the field, or the line of `develop`. In a pinned window it fills the
//! window.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Align, Label, Orientation, gdk, gio, glib};

use super::attach::{self, Attached, Has, Told, Tray};
use super::chat::{Change, Chat, Exchange, State, Step, capitalized};
use super::develop::{Develop, Develops};
use super::messages::{self, Acts};
use super::pill::{self, Pill};
use super::quick::{LIST_MAX, NAMES_MAX, Quick, QuickSearch};
use super::standing::{Line, in_words};
use crate::apart::{self, Super};
use crate::approval::{ARM, Detail, asked_again, said};
use crate::cover::{Look, Over, Screen};
use crate::runs::Id;
use crate::usage::{self, Payer, Usage, widget::usage_row};
use crate::watch::{
    self, Agent, AgentModel, AgentOption, Answer, Approval, Choice, ModelOption, Source,
};
use skyarch_apps::coding::Aim;
use skyarch_settings::effort::{after_model, effort_control};
use skyarch_settings::logo::agent_icon_name;
use skyarch_skills::SkillKind;
use skyarch_ui::{Select, icon};

/// What the view asks of whoever owns it: to ask `text` in `chat`, with what is attached, or (`fresh`) in a new chat
/// beside it.
pub type Ask = Box<dyn Fn(&Rc<Chat>, String, Vec<Attached>, Where)>;

/// Where a request is asked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Where {
    /// In the chat shown.
    #[default]
    Here,
    /// In a new chat, unless that one is new: Ctrl.
    Fresh,
    /// In a new chat on the next free workspace, where the person goes: Super.
    Apart,
}

/// Takes away what else of the shell lies over what it is given, and says whether something did.
pub type Uncover = Rc<dyn Fn(&Look) -> Over>;

/// Told the height of the suggestions.
type Fitted = Box<dyn Fn(i32)>;

/// In a compact view, the most the transcript takes, in layout pixels: the card's height without
/// suggestions, less its header, the field and the keys.
pub const BODY_MAX: i32 = 520;
/// The least it is given, on however small a screen: it scrolls.
pub const BODY_LEAST: i32 = 80;
/// The least room for suggestions on a small screen: one of them.
pub const LIST_ONE: i32 = 60;
/// A compact view's width before it is shown, for measuring: the card's.
const WIDTH_GUESS: i32 = 640;
/// By when GTK has measured what changed.
const SETTLES: Duration = Duration::from_millis(30);
/// The tallest an approval shows what it would do without scrolling, in layout pixels: low enough
/// that its buttons and Stop are in view with it in a small window.
const DETAIL_HEIGHT: i32 = 160;

/// Told whether something is dragged over a view.
type Dragged = Box<dyn Fn(bool)>;

/// What the card's field says while it is empty.
const PLACEHOLDER: &str = "Ask skyarch, or search apps and files…";
/// The same for a screen reader.
const SPOKEN: &str = "Ask skyarch, or search apps, settings and files";

/// What is on the `clipboard`, if it is to be attached.
async fn pasted(clipboard: &gdk::Clipboard, has: Has) -> Vec<(String, Source)> {
    const FIRST: glib::Priority = glib::Priority::DEFAULT;
    match has {
        Has::Files => {
            let list = gdk::FileList::static_type();
            let read = clipboard.read_value_future(list, FIRST).await;
            read.map(|value| attach::files(&value)).unwrap_or_default()
        }
        Has::Picture(kind) => match clipboard.read_future(&[kind], FIRST).await {
            Ok((stream, _)) => picture(stream, "Pasted picture").await,
            Err(_) => Vec::new(),
        },
        Has::Text => match clipboard.read_text_future().await {
            Ok(Some(text)) if attach::is_long(&text) => {
                let text = Source::Bytes(text.as_str().as_bytes().to_vec());
                vec![("Pasted text".into(), text)]
            }
            _ => Vec::new(),
        },
        Has::Nothing => Vec::new(),
    }
}

/// What was let go over the field.
async fn let_go(drop: &gdk::Drop) -> Vec<(String, Source)> {
    const FIRST: glib::Priority = glib::Priority::DEFAULT;
    match attach::has(&drop.formats()) {
        Has::Files => {
            let list = gdk::FileList::static_type();
            let read = drop.read_value_future(list, FIRST).await;
            read.map(|value| attach::files(&value)).unwrap_or_default()
        }
        Has::Picture(kind) => match drop.read_future(&[kind], FIRST).await {
            Ok((stream, _)) => picture(stream, "Picture").await,
            Err(_) => Vec::new(),
        },
        Has::Text | Has::Nothing => Vec::new(),
    }
}

async fn picture(stream: gio::InputStream, name: &str) -> Vec<(String, Source)> {
    match attach::bytes(stream).await {
        Ok(bytes) if !bytes.is_empty() => vec![(name.into(), Source::Bytes(bytes))],
        _ => Vec::new(),
    }
}

/// What answers in `chat`: what was chosen for it, else the default.
fn answers(chat: Option<&Chat>, agent: &Agent) -> Choice {
    if let Some(choice) = chat.and_then(Chat::choice) {
        return choice;
    }
    let default = agent.agents.iter().find(|a| a.id == agent.default_agent);
    Choice {
        agent: agent.default_agent.clone(),
        model: default.and_then(|a| a.default_model.clone()),
        effort: default.and_then(|a| a.default_effort.clone()),
    }
}

/// A chat's transcript and composer.
pub struct ChatView {
    root: gtk::Box,
    scroller: gtk::ScrolledWindow,
    transcript: gtk::Box,
    entry: gtk::Entry,
    /// What is attached to what is being written, over the field.
    tray: Rc<Tray>,
    /// It is asked once that is read; whether in a new chat.
    once_read: Cell<Option<Where>>,
    /// What the settings put at the field's beginning last.
    begun: RefCell<String>,
    /// What answers, as last told.
    agent: RefCell<Agent>,
    /// Told when something is typed or attached.
    typed: RefCell<Vec<Rc<dyn Fn()>>>,
    /// Told when something is dragged over the view, and when it leaves.
    dragged: RefCell<Option<Dragged>>,
    /// The chat shown, and the number its watcher has.
    chat: RefCell<Option<(Rc<Chat>, u64)>>,
    /// Each exchange's widget, by the exchange's key, in order.
    rows: RefCell<Vec<(u64, Row)>>,
    /// As tall as what it shows (the card), not filling its window.
    compact: bool,
    /// How much less than [`BODY_MAX`] the screen has room for.
    missing: Cell<i32>,
    /// The most the suggestions may take under the field.
    under: Cell<i32>,
    quick: Option<Rc<QuickSearch>>,
    /// The marks on the skills that the field calls.
    pill: Pill,
    /// The field can be for the person's developer agent.
    develop: Option<Rc<Develop>>,
    /// Told what the suggestions take each time that may have changed.
    fitted: RefCell<Option<Fitted>>,
    send: gtk::Button,
    /// Where asking goes now: in a new chat while Ctrl is held in a compact view and the chat shown
    /// already has exchanges, apart while Super is.
    goes: Cell<Where>,
    /// The newest is in view, and stays there as what is shown grows: until the person scrolls up.
    at_end: Rc<Cell<bool>>,
    /// When what the transcript shows last moved: an approval's buttons take no click for a
    /// moment after, so one meant for what was there before answers nothing.
    moved: Cell<Instant>,
    /// When something that lay over an approval here last went: nobody could read it whole until then.
    uncovered: Cell<Option<Instant>>,
    /// Asked at a yes.
    uncover: RefCell<Option<Uncover>>,
    /// The exchange, by its key, with an approval that a yes didn't count for, and whether the line that
    /// says why is to be in view, not the approval's start.
    held: Cell<Option<(u64, bool)>>,
    /// The view scrolls by itself.
    scrolls: Cell<bool>,
    me: Weak<ChatView>,
}

/// How much of an approval in a chat is in view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InView {
    Whole,
    Part,
    /// It is higher than the view.
    Never,
}

impl InView {
    /// Of one that begins `from` the top of a view that is `room` high.
    fn of(from: f32, height: f32, room: f32) -> InView {
        // Pixels are whole on the screen, not in the layout.
        const OFF: f32 = 1.0;
        if height > room + OFF {
            InView::Never
        } else if from < -OFF || from + height > room + OFF {
            InView::Part
        } else {
            InView::Whole
        }
    }
}

/// An exchange's widget.
struct Row {
    root: gtk::Box,
    /// Its approval, while it waits for one, and the line there that says why a yes doesn't count.
    asks: Option<(gtk::Box, Label)>,
    /// What it does now, while it runs.
    doing: Option<Label>,
}

impl ChatView {
    /// A view; `card` adds the quick search and the way to a developer agent, and makes it compact.
    /// Without it only skills are suggested.
    pub fn new(ask: Ask, card: Option<(Quick, Develops)>) -> Rc<ChatView> {
        let compact = card.is_some();
        let (quick, develops) = card.unzip();
        let root = gtk::Box::new(Orientation::Vertical, 0);
        root.set_vexpand(!compact);

        // The transcript, newest at the bottom.
        let transcript: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Vertical)
            .property("spacing", 18)
            .property("accessible-role", gtk::AccessibleRole::Log)
            .build();
        transcript.add_css_class("transcript");
        transcript.update_property(&[gtk::accessible::Property::Label("Conversation")]);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_vexpand(!compact);
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_child(Some(&transcript));
        // Its content is as tall as it wants to be: at its least, a long command in an approval
        // would be a line or two.
        if let Some(viewport) = scroller.child().and_downcast::<gtk::Viewport>() {
            viewport.set_vscroll_policy(gtk::ScrollablePolicy::Natural);
        }
        root.append(&scroller);

        // Where to ask. Voice asks in the chat in front (`Conversation::said`).
        let composer = gtk::Box::new(Orientation::Vertical, 8);
        composer.add_css_class("composer");
        let tray = Tray::new();
        composer.append(&tray.root);
        let field = gtk::Box::new(Orientation::Horizontal, 10);
        let entry = gtk::Entry::new();
        entry.set_hexpand(true);
        if compact {
            entry.set_placeholder_text(Some(PLACEHOLDER));
            entry.update_property(&[gtk::accessible::Property::Label(SPOKEN)]);
        } else {
            entry.set_placeholder_text(Some("Ask skyarch…"));
            entry.update_property(&[gtk::accessible::Property::Label("Ask skyarch")]);
        }
        let pill = Pill::over_entry(&entry);
        field.append(&pill.root);
        let develop = develops.map(Develop::new);
        if let Some(develop) = &develop {
            field.append(&develop.button);
        }
        let send = gtk::Button::new();
        send.set_child(Some(&icon("lucide-arrow-up-symbolic")));
        send.add_css_class("send");
        // As tall as the field, however tall that is; its width stays.
        send.set_valign(Align::Fill);
        send.set_tooltip_text(Some("Ask · Enter"));
        send.update_property(&[gtk::accessible::Property::Label("Ask")]);
        field.append(&send);
        composer.append(&field);
        let quick = QuickSearch::new(&entry, quick.unwrap_or_else(Quick::skills));
        root.append(&composer);
        if let Some(develop) = &develop {
            root.append(&develop.line);
        }
        root.append(&quick.scroller);
        if compact {
            root.append(&quick.hints);
        } else {
            // The field is at the window's end, and stays there.
            root.reorder_child_after(&quick.scroller, Some(&scroller));
            quick.is_over_field();
        }

        let view = Rc::new_cyclic(|me| ChatView {
            root,
            scroller,
            transcript,
            entry,
            tray,
            once_read: Cell::default(),
            begun: RefCell::default(),
            agent: RefCell::default(),
            typed: RefCell::default(),
            dragged: RefCell::default(),
            chat: RefCell::default(),
            rows: RefCell::default(),
            compact,
            missing: Cell::new(0),
            under: Cell::new(LIST_MAX),
            quick: Some(quick),
            pill,
            develop,
            fitted: RefCell::default(),
            send: send.clone(),
            goes: Cell::default(),
            at_end: Rc::new(Cell::new(true)),
            moved: Cell::new(Instant::now()),
            uncovered: Cell::default(),
            uncover: RefCell::default(),
            held: Cell::default(),
            scrolls: Cell::default(),
            me: me.clone(),
        });
        // Shown again, or scrolled: other buttons are under the pointer than a moment ago.
        let moved = {
            let weak = Rc::downgrade(&view);
            move || {
                if let Some(view) = weak.upgrade() {
                    view.moved.set(Instant::now());
                }
            }
        };
        let scrolled = moved.clone();
        view.transcript.connect_map(move |_| moved());
        let weak = Rc::downgrade(&view);
        view.scroller.vadjustment().connect_value_changed(move |_| {
            scrolled();
            if let Some(view) = weak.upgrade().filter(|view| !view.scrolls.get()) {
                view.held.take();
            }
        });
        view.stay_at_end();
        if let Some(quick) = &view.quick {
            // After the suggestions follow the text.
            let weak = Rc::downgrade(&view);
            quick.connect_shown(move || {
                if let Some(view) = weak.upgrade() {
                    view.fit();
                }
            });
        }

        if let Some(develop) = &view.develop {
            let weak = Rc::downgrade(&view);
            develop.button.connect_toggled(move |button| {
                if let Some(view) = weak.upgrade() {
                    view.turned(button.is_active());
                }
            });
            let weak = Rc::downgrade(&view);
            develop.connect_changed(move || {
                if let Some(view) = weak.upgrade() {
                    view.say_what_it_is_for();
                    view.fit();
                }
            });
        }

        let ask = Rc::new(ask);
        let (weak, asks) = (Rc::downgrade(&view), ask.clone());
        view.entry.connect_activate(move |_| {
            if let Some(view) = weak.upgrade() {
                view.ask(&asks, Where::Here);
            }
        });
        view.take_attachments(&ask, &composer);
        let weak = Rc::downgrade(&view);
        send.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.ask(&ask, view.goes.get());
            }
        });
        if compact {
            // Ctrl+Enter asks in a new chat; while Ctrl is held the send button says so. Ctrl is
            // followed by its own presses and releases: the `modifiers` signal gives the state
            // from before the key, so a release would still read as held.
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(&view);
            keys.connect_key_pressed(move |_, key, _, state| {
                let Some(view) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if matches!(key, gdk::Key::Control_L | gdk::Key::Control_R) {
                    view.set_goes(Where::Fresh);
                }
                let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter);
                // The entry's text widget has the focus, not the entry.
                let typing = view
                    .entry
                    .state_flags()
                    .contains(gtk::StateFlags::FOCUS_WITHIN);
                if typing && apart::is_apart(key, state) {
                    let lit = view.goes.replace(Where::Apart);
                    view.send.emit_clicked();
                    // Not sent, as nothing was written: it looks as before.
                    if view.goes.get() == Where::Apart {
                        view.goes.set(lit);
                    }
                    return glib::Propagation::Stop;
                }
                // Back to asking, and only the next one hides the card.
                let chooses = view.develop.as_ref().is_some_and(|its| its.is_choosing());
                if key == gdk::Key::Escape && !chooses && view.set_develops(false) {
                    return glib::Propagation::Stop;
                }
                if enter && typing && state.contains(gdk::ModifierType::CONTROL_MASK) {
                    view.set_goes(Where::Fresh);
                    view.send.emit_clicked();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            let weak = Rc::downgrade(&view);
            keys.connect_key_released(move |_, key, _, _| {
                if matches!(key, gdk::Key::Control_L | gdk::Key::Control_R)
                    && let Some(view) = weak.upgrade()
                {
                    view.set_goes(Where::Here);
                }
            });
            // Let go elsewhere: not held here any more.
            let focus = gtk::EventControllerFocus::new();
            let weak = Rc::downgrade(&view);
            focus.connect_leave(move |_| {
                if let Some(view) = weak.upgrade() {
                    view.set_goes(Where::Here);
                }
            });
            view.root.add_controller(focus);
            view.root.add_controller(keys);
        }
        view
    }

    /// Asks what the field holds, where it `goes`, and empties it.
    fn ask(&self, ask: &Ask, goes: Where) {
        let text = self.entry.text().trim().to_owned();
        let Some(chat) = self.chat() else { return };
        let develops = self.develop.as_ref().filter(|develop| develop.is_on());
        // A developer agent can be opened without a word.
        if develops.is_none() && text.is_empty() && self.tray.is_empty() {
            return;
        }
        self.once_read.set(None);
        if self.tray.is_reading() {
            self.once_read.set(Some(goes));
            return;
        }
        if !self.tray.can_send() {
            self.tray.insist();
            return;
        }
        if let Some(develop) = develops {
            if develop.start(&text, self.tray.sources(), goes == Where::Apart) {
                self.tray.drop_all();
                self.entry.set_text("");
                self.set_develops(false);
                self.tray_changed();
                self.set_goes(Where::Here);
            }
            return;
        }
        // One that it calls is off: that comes first.
        if self
            .quick
            .as_ref()
            .is_some_and(|quick| quick.asks_for_off(&text))
        {
            return;
        }
        let attached = self.tray.take();
        self.tray_changed();
        self.entry.set_text("");
        self.set_goes(Where::Here);
        let goes = match goes {
            Where::Fresh if chat.is_empty() => Where::Here,
            goes => goes,
        };
        ask(&chat, text, attached, goes);
    }

    /// Puts `words` in the field, in place of those that were put there last so, and the keyboard after them. What the
    /// person typed stays behind them.
    pub fn begins(&self, words: &str) {
        let text = begun(
            words,
            &self.begun.replace(words.to_owned()),
            &self.entry.text(),
        );
        self.entry.set_text(&text);
        self.entry.grab_focus_without_selecting();
        self.entry.set_position(words.chars().count() as i32);
    }

    /// Whether the person sees `chat` here.
    pub fn shows(&self, chat: &Rc<Chat>) -> bool {
        self.root.is_mapped() && self.chat().is_some_and(|its| Rc::ptr_eq(&its, chat))
    }

    /// Whether what is attached to the field can be sent now; it says so if it can't.
    pub fn can_give(&self) -> bool {
        let can = self.tray.is_empty() || (!self.tray.is_reading() && self.tray.can_send());
        if !can {
            self.tray.insist();
        }
        can
    }

    /// What is attached to the field, for a request that was said: it leaves the field, what is typed there stays.
    pub fn give_attached(&self) -> Vec<Attached> {
        if self.tray.is_empty() {
            return Vec::new();
        }
        let attached = self.tray.take();
        self.tray_changed();
        attached
    }

    /// Has pictures, files and long text that are pasted or dropped attached.
    fn take_attachments(self: &Rc<Self>, ask: &Rc<Ask>, composer: &gtk::Box) {
        let (changes, puts) = (Rc::downgrade(self), Rc::downgrade(self));
        let asks = ask.clone();
        self.tray.tell(Told {
            changed: Box::new(move || {
                if let Some(view) = changes.upgrade() {
                    view.tray_changed();
                    if !view.tray.is_reading()
                        && let Some(goes) = view.once_read.take()
                    {
                        view.ask(&asks, goes);
                    }
                }
            }),
            put_back: Box::new(move |text| {
                if let Some(view) = puts.upgrade() {
                    let mut at = view.entry.position();
                    view.entry.insert_text(text, &mut at);
                    view.focus();
                    view.entry.set_position(at);
                }
            }),
        });
        let weak = Rc::downgrade(self);
        self.entry.connect_changed(move |_| {
            if let Some(view) = weak.upgrade() {
                view.once_read.set(None);
                view.tray.typed();
                view.was_typed();
            }
        });
        let Some(text) = self.entry.delegate().and_downcast::<gtk::Text>() else {
            return;
        };
        // Also from the menu, and with Shift+Insert.
        let typed = Rc::new(Cell::new(false));
        let weak = Rc::downgrade(self);
        text.connect_paste_clipboard(move |text| {
            // GTK pastes what is short itself, so that undoing is its own too.
            if typed.replace(false) {
                return;
            }
            let clipboard = text.clipboard();
            let has = attach::has(&clipboard.formats());
            if has == Has::Nothing {
                return;
            }
            text.stop_signal_emission_by_name("paste-clipboard");
            let (weak, text, typed) = (weak.clone(), text.downgrade(), typed.clone());
            glib::spawn_future_local(async move {
                let sources = pasted(&clipboard, has).await;
                let (Some(view), Some(text)) = (weak.upgrade(), text.upgrade()) else {
                    return;
                };
                if !sources.is_empty() {
                    view.attach(sources);
                } else if attach::has(&clipboard.formats()) != Has::Nothing {
                    typed.set(true);
                    text.emit_by_name::<()>("paste-clipboard", &[]);
                }
            });
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, held| {
            let held = held & gtk::accelerator_get_default_mod_mask();
            let undoes = key == gdk::Key::z && held == gdk::ModifierType::CONTROL_MASK;
            match weak.upgrade() {
                Some(view) if undoes && view.tray.undo() => glib::Propagation::Stop,
                _ => glib::Propagation::Proceed,
            }
        });
        self.entry.add_controller(keys);

        let drops =
            gtk::DropTargetAsync::new(Some(attach::dropped_formats()), gdk::DragAction::COPY);
        // Before the field's own, which would type a file's address.
        drops.set_propagation_phase(gtk::PropagationPhase::Capture);
        drops.connect_accept(|_, drop| {
            matches!(attach::has(&drop.formats()), Has::Files | Has::Picture(_))
        });
        let dropped = Rc::new(Cell::new(false));
        let over = {
            let (weak, composer) = (Rc::downgrade(self), composer.downgrade());
            Rc::new(move |over: bool| {
                if let Some(composer) = composer.upgrade() {
                    match over {
                        true => composer.add_css_class("dropping"),
                        false => composer.remove_css_class("dropping"),
                    }
                }
                weak.upgrade()
            })
        };
        let (enters, enter, went) = (over.clone(), dropped.clone(), dropped.clone());
        drops.connect_drag_enter(move |_, _, _, _| {
            enter.set(false);
            if let Some(view) = enters(true) {
                view.is_dragged(true);
            }
            gdk::DragAction::COPY
        });
        let leaves = over.clone();
        drops.connect_drag_leave(move |_, _| {
            if let Some(view) = leaves(false)
                && !went.get()
            {
                view.is_dragged(false);
            }
        });
        drops.connect_drop(move |_, drop, _, _| {
            dropped.set(true);
            let Some(view) = over(false) else {
                return false;
            };
            let (weak, drop) = (Rc::downgrade(&view), drop.clone());
            glib::spawn_future_local(async move {
                let sources = let_go(&drop).await;
                let took = !sources.is_empty();
                if let Some(view) = weak.upgrade().filter(|_| took) {
                    view.attach(sources);
                    view.focus();
                }
                drop.finish(match took {
                    true => gdk::DragAction::COPY,
                    false => gdk::DragAction::empty(),
                });
            });
            true
        });
        self.root.add_controller(drops);
    }

    fn is_dragged(&self, over: bool) {
        if let Some(dragged) = &*self.dragged.borrow() {
            dragged(over);
        }
    }

    /// Calls `dragged` when something is dragged over the view from elsewhere, and when it leaves.
    pub fn connect_dragged(&self, dragged: impl Fn(bool) + 'static) {
        self.dragged.replace(Some(Box::new(dragged)));
    }

    fn attach(&self, sources: Vec<(String, Source)>) {
        self.tray.add(sources);
        self.was_typed();
    }

    fn was_typed(&self) {
        self.typed.borrow().iter().for_each(|typed| typed());
    }

    /// Follows Super for the send button and the suggestions, while `window` shows, which it is in.
    pub fn follow_super(&self, window: &impl IsA<gtk::Widget>) {
        let me = self.me.clone();
        apart::follow(window, move |held| {
            let Some(view) = me.upgrade() else { return };
            view.set_goes(match held {
                Super::Up => Where::Here,
                _ => Where::Apart,
            });
            if let Some(quick) = &view.quick {
                let on = (held != Super::Up).then(|| quick.next()).flatten();
                quick.is_held(held, on);
            }
        });
    }

    fn is_for_develop(&self) -> bool {
        self.develop.as_ref().is_some_and(|develop| develop.is_on())
    }

    /// Has the field be for the person's developer agent, or for skyarch's again. Whether that is new.
    pub fn set_develops(&self, on: bool) -> bool {
        let new = self.develop.as_ref().filter(|its| its.is_on() != on);
        new.inspect(|develop| develop.button.set_active(on));
        new.is_some()
    }

    /// Has the field be for a developer agent that makes `aim`.
    pub fn develops_for(&self, aim: Aim) {
        self.set_develops(true);
        if let Some(develop) = &self.develop {
            develop.set_aim(aim);
        }
        self.focus();
    }

    /// The same, to change the skill `id` of the kind `kind`.
    pub fn changes_skill(&self, kind: SkillKind, id: &str) {
        self.develops_for(Aim::Skill(kind));
        if let Some(develop) = &self.develop {
            develop.set_skill(kind, id);
        }
        self.say_what_it_is_for();
    }

    /// The shortcut for it: there, or back.
    pub fn toggle_develop(&self) {
        self.set_develops(!self.is_for_develop());
    }

    /// Has the field ask again, unless something was typed or attached for the developer agent.
    pub fn forget_develop(&self) {
        if self.entry.text().trim().is_empty() && self.tray.is_empty() {
            self.set_develops(false);
        }
    }

    fn turned(&self, on: bool) {
        self.once_read.set(None);
        self.tray.set_by_path(on);
        if let Some(develop) = &self.develop {
            develop.turned(on);
            // A slash there is the developer agent's own.
            self.pill.is_off(on);
        }
        self.tray_changed();
        if let Some(quick) = &self.quick {
            quick.name(&self.entry);
        }
        self.set_goes(match self.goes.get() {
            Where::Fresh => Where::Here,
            goes => goes,
        });
        self.say_where();
        // Another workspace may be free for it.
        if let Some(quick) = &self.quick
            && self.goes.get() == Where::Apart
        {
            quick.asks_on_next();
        }
        self.focus();
    }

    /// The field in words: whom it asks, and for what.
    fn say_what_it_is_for(&self) {
        let any = !self.tray.is_empty();
        let on = self.is_for_develop();
        if let Some(quick) = &self.quick {
            let enter = self.develop.as_ref().filter(|_| on);
            quick.develops(enter.map(|develop| develop.enter()).as_deref());
        }
        let develops = self.develop.as_ref().map(|develop| develop.question());
        let develops = develops.unwrap_or_default();
        let asks = match (on, any, self.compact) {
            (true, ..) => &develops,
            (false, true, _) => "Ask about it, or just send it…",
            (false, false, true) => PLACEHOLDER,
            (false, false, false) => "Ask skyarch…",
        };
        self.entry.set_placeholder_text(Some(asks));
        let spoken = match (on, self.compact) {
            (true, _) => &develops,
            (false, true) => SPOKEN,
            (false, false) => "Ask skyarch",
        };
        self.entry
            .update_property(&[gtk::accessible::Property::Label(spoken)]);
        self.say_where();
    }

    /// What is attached changed, or whom it is for: what the field is for, who can have it, and how tall it all is.
    fn tray_changed(&self) {
        let only = !self.tray.is_empty() || self.is_for_develop();
        if let Some(quick) = &self.quick {
            quick.only_asks(only, &self.entry.text());
        }
        self.say_what_it_is_for();
        self.see_who_answers();
        // What had the keyboard went.
        if self.tray.lost_focus() {
            self.focus();
        }
        self.fit();
    }

    /// Says so if whoever answers in the chat can't have what is attached.
    fn see_who_answers(&self) {
        // That one is given where the files are.
        if self.is_for_develop() {
            return self.tray.set_cannot(None);
        }
        let agent = self.agent.borrow();
        let choice = answers(self.chat().as_deref(), &agent);
        self.tray
            .set_cannot(attach::cannot(&agent, &choice, &self.tray.kinds()));
    }

    /// What can answer, and what does.
    pub fn show_agent(&self, agent: &Agent) {
        *self.agent.borrow_mut() = agent.clone();
        if let Some(develop) = &self.develop {
            develop.show_agents(&agent.agents);
        }
        if !self.tray.is_empty() {
            self.see_who_answers();
            self.fit();
        }
    }

    /// Shows on the send button whether asking starts a new chat, a green plus, or does so apart: it glows green.
    fn set_goes(&self, goes: Where) {
        let goes = match goes {
            Where::Fresh if self.is_for_develop() => Where::Here,
            Where::Fresh if self.chat().is_none_or(|chat| chat.is_empty()) => Where::Here,
            goes => goes,
        };
        if goes == self.goes.replace(goes) {
            return;
        }
        self.say_where();
    }

    /// Has the send button say what it does now.
    fn say_where(&self) {
        let goes = self.goes.get();
        let does = match &self.develop {
            Some(develop) if develop.is_on() => match develop.name() {
                Some(name) => format!("Start {name}"),
                None => "Start a developer agent".to_owned(),
            },
            _ => "Ask".to_owned(),
        };
        let apart = apart::keys();
        let (icon_name, spoken, key) = match goes {
            Where::Here => ("lucide-arrow-up-symbolic", does, "Enter"),
            Where::Fresh => (
                "lucide-plus-symbolic",
                format!("{does} in a new chat"),
                "Ctrl Enter",
            ),
            Where::Apart => (
                "lucide-arrow-up-symbolic",
                format!("{does} in a new workspace"),
                apart.as_str(),
            ),
        };
        self.send.set_child(Some(&icon(icon_name)));
        self.send
            .set_tooltip_text(Some(&format!("{spoken} · {key}")));
        self.send
            .update_property(&[gtk::accessible::Property::Label(&spoken)]);
        for (class, on) in [("fresh", Where::Fresh), ("apart-send", Where::Apart)] {
            match goes == on {
                true => self.send.add_css_class(class),
                false => self.send.remove_css_class(class),
            }
        }
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// The chat shown, if any.
    pub fn chat(&self) -> Option<Rc<Chat>> {
        self.chat.borrow().as_ref().map(|(chat, _)| chat.clone())
    }

    /// Shows `chat`, and follows it from now on.
    pub fn show_chat(self: &Rc<Self>, chat: &Rc<Chat>) {
        if self.chat().is_some_and(|shown| Rc::ptr_eq(&shown, chat)) {
            return;
        }
        self.moved.set(Instant::now());
        self.held.take();
        self.let_go();
        while let Some(child) = self.transcript.first_child() {
            self.transcript.remove(&child);
        }
        self.rows.borrow_mut().clear();
        if chat.is_empty() {
            self.transcript.append(&hint());
        }
        let keys: Vec<u64> = chat.exchanges().iter().map(|e| e.key).collect();
        for key in keys {
            self.append(chat, key);
        }
        let weak = Rc::downgrade(self);
        let watched = Rc::downgrade(chat);
        let watcher = chat.watch(move |change| {
            if let (Some(view), Some(chat)) = (weak.upgrade(), watched.upgrade()) {
                view.changed(&chat, *change);
            }
        });
        *self.chat.borrow_mut() = Some((chat.clone(), watcher));
        self.see_who_answers();
        self.fit();
        self.scroll_to_end();
    }

    /// Stops following the chat shown.
    pub fn let_go(&self) {
        if let Some((chat, watcher)) = self.chat.borrow_mut().take() {
            chat.unwatch(watcher);
        }
    }

    /// Calls `typed` whenever the text in the field changes, or something is attached.
    pub fn connect_typed(&self, typed: impl Fn() + 'static) {
        self.typed.borrow_mut().push(Rc::new(typed));
    }

    #[cfg(test)]
    pub fn type_in(&self, text: &str) {
        self.entry.set_text(text);
    }

    /// As with the keyboard: the cursor is after it.
    #[cfg(test)]
    pub fn type_with_cursor(&self, text: &str) {
        self.type_in("");
        let field = self.entry.delegate().and_downcast::<gtk::Text>();
        let field = field.expect("its text");
        field.emit_by_name::<()>("insert-at-cursor", &[&text]);
    }

    #[cfg(test)]
    pub fn typed(&self) -> String {
        self.entry.text().into()
    }

    /// Has the field get the keyboard once a menu of the line under it closes ([`gives_back`]).
    pub fn takes_back_keyboard(self: &Rc<Self>) {
        for (button, menu) in self.develop.iter().flat_map(|develop| develop.menus()) {
            gives_back(button, menu, self);
        }
    }

    /// Puts the keyboard in the field to ask in, where the cursor was in what is typed there.
    pub fn focus(&self) {
        self.entry.grab_focus_without_selecting();
    }

    fn changed(&self, chat: &Rc<Chat>, change: Change) {
        // Its words alone change: Stop stays where the pointer has it, and nothing scrolls.
        if let Change::Progress(key) = change {
            let exchanges = chat.exchanges();
            let exchange = exchanges.iter().find(|e| e.key == key);
            let rows = self.rows.borrow();
            let row = rows.iter().find(|(k, _)| *k == key);
            if let (Some(exchange), Some((_, row))) = (exchange, row)
                && let Some(doing) = &row.doing
            {
                doing.set_text(&in_words(exchange));
            }
            return;
        }
        self.moved.set(Instant::now());
        match change {
            Change::Added(key) => {
                // The hint goes once there is something to show.
                if let Some(first) = self.transcript.first_child()
                    && first.has_css_class("empty")
                {
                    self.transcript.remove(&first);
                }
                self.append(chat, key);
            }
            Change::Updated(key) => self.renew(chat, key),
            Change::Dropped(key) => {
                let mut rows = self.rows.borrow_mut();
                let at = rows.iter().position(|(k, _)| *k == key);
                let at = at.unwrap_or(rows.len());
                if at < rows.len() {
                    let (_, row) = rows.remove(at);
                    let focused = row.root.state_flags();
                    self.transcript.remove(&row.root);
                    if focused.contains(gtk::StateFlags::FOCUS_WITHIN) {
                        self.focus();
                    }
                }
                let next = rows.get(at).map(|(key, _)| *key);
                drop(rows);
                // It may have left out its time, as the one before it had the same.
                if let Some(next) = next {
                    self.renew(chat, next);
                }
            }
            Change::Title => {}
            // What is attached may not be for that one.
            Change::Agent => self.see_who_answers(),
            Change::Progress(_) => return,
        }
        self.fit();
        // What the person is to read stays in view, unless they ask for something else.
        if self.held().is_some() && !matches!(change, Change::Added(_)) {
            self.show_held();
        } else {
            self.held.take();
            self.scroll_to_end();
        }
    }

    /// The screen has room for `missing` pixels less than a compact view at its tallest, and for
    /// suggestions of `under` pixels below that.
    pub fn set_room(&self, missing: i32, under: i32) {
        self.missing.set(missing);
        self.under.set(under);
        self.fit();
    }

    /// Calls `fitted` with the height of the suggestions, 0 for none, each time that may have changed.
    pub fn connect_fitted(&self, fitted: impl Fn(i32) + 'static) {
        self.fitted.replace(Some(Box::new(fitted)));
    }

    /// In a compact view, sizes the transcript to what it shows, up to [`BODY_MAX`], hidden while the
    /// chat is empty, and the suggestions to what there is room for under the field. Neither takes
    /// from the other: the chat stays as it is while suggestions come and go.
    fn fit(&self) {
        let width = match self.root.width() {
            0 => WIDTH_GUESS,
            width => width,
        };
        if !self.compact {
            if let Some(quick) = &self.quick {
                // It takes of the chat, and leaves a little of that. The field is the last.
                let field = self.root.last_child().map_or(0, |field| field.height());
                let room = self.root.height() - field - BODY_LEAST;
                let most = (f64::from(NAMES_MAX) * skyarch_ui::text_scale()) as i32;
                quick.fit(width, most.min(room).max(LIST_ONE));
            }
            return;
        }
        // Under the field too, where it takes the suggestions' room: it is there only without them.
        let line = match &self.develop {
            Some(develop) if develop.line.is_visible() => {
                develop.line.measure(Orientation::Vertical, width).1
            }
            _ => 0,
        };
        let list = self
            .quick
            .as_ref()
            .map_or(0, |quick| quick.fit(width, self.under.get()));
        let shown = self.chat().is_some_and(|chat| !chat.is_empty());
        self.scroller.set_visible(shown);
        // What is attached takes of the transcript, so that the card gets no taller than it may.
        let attached = match self.tray.root.is_visible() {
            true => self.tray.root.measure(Orientation::Vertical, width).1 + 8,
            false => 0,
        };
        let room = (BODY_MAX - self.missing.get() - attached).max(BODY_LEAST);
        let natural = self.transcript.measure(Orientation::Vertical, width).1;
        self.scroller.set_min_content_height(-1);
        self.scroller.set_max_content_height(room);
        self.scroller.set_min_content_height(natural.min(room));
        if let Some(fitted) = &*self.fitted.borrow() {
            fitted(list + line);
        }
    }

    /// Has `uncover` asked at each yes. Until then none counts.
    pub fn connect_covered(&self, uncover: Uncover) {
        *self.uncover.borrow_mut() = Some(uncover);
    }

    /// The approvals that show.
    fn shown_asks(&self) -> Vec<gtk::Box> {
        let rows = self.rows.borrow();
        let asks = rows.iter().filter_map(|(_, row)| row.asks.as_ref());
        let asks = asks.map(|(asks, _)| asks.clone());
        asks.filter(|asks| asks.is_mapped()).collect()
    }

    /// Whether an approval shows here.
    pub fn asks(&self) -> bool {
        !self.shown_asks().is_empty()
    }

    /// Something goes that lay over what `was_over` says so of.
    pub fn goes(&self, screen: Option<&Screen>, was_over: impl Fn(&Look) -> bool) {
        let look = |asks: &gtk::Box| Look::chat(screen?, asks);
        // Not known: it may have been.
        let over = |asks: &gtk::Box| look(asks).is_none_or(|look| was_over(&look));
        if self.shown_asks().iter().any(over) {
            self.uncovered();
        }
    }

    /// Something that may have lain over an approval here has gone.
    pub fn uncovered(&self) {
        self.uncovered.set(Some(Instant::now()));
    }

    /// Whether a click answers the approval `asks` now. A yes to one that couldn't be read whole doesn't:
    /// `hint`, under its buttons, says why.
    fn answers(&self, approves: bool, asks: &gtk::Box, hint: &Label) -> bool {
        if self.moved.get().elapsed() < ARM {
            return false;
        }
        if !approves {
            return true;
        }
        let shown = self.in_view(asks, hint);
        let why = match shown {
            InView::Whole => match self.lies_over(asks) {
                Over::Nothing => return true,
                Over::Cleared => "Something lay over this. Read it, then approve it.",
                Over::Stays(why) => why,
            },
            InView::Part => "Not all of this was in view. Read it, then approve it.",
            InView::Never => {
                "This is higher than the chat's window. Answer it at the top of the screen."
            }
        };
        hint.set_text(why);
        hint.set_visible(true);
        // It may be scrolled, or another thing is where it was.
        self.moved.set(Instant::now());
        self.fit();
        let rows = self.rows.borrow();
        let its = |row: &Row| row.asks.as_ref().is_some_and(|(its, _)| its == asks);
        let key = rows.iter().find_map(|(key, row)| its(row).then_some(*key));
        self.held.set(key.map(|key| (key, shown == InView::Never)));
        drop(rows);
        self.show_held();
        false
    }

    /// What of the shell lies over `asks`, or did just now; and takes it away.
    fn lies_over(&self, asks: &gtk::Box) -> Over {
        let uncover = self.uncover.borrow().clone();
        let look = Screen::now().and_then(|screen| Look::chat(&screen, asks));
        let (Some(look), Some(uncover)) = (look, uncover) else {
            return Over::Stays(
                "It can't be told whether something lies over this. Answer it at the top of the \
                 screen.",
            );
        };
        let just_now = |gone: Instant| gone.elapsed() < ARM;
        let went = self.uncovered.get().is_some_and(just_now);
        uncover(&look).max(went.into())
    }

    /// How much of `asks` is in view, whatever of its `hint` is.
    fn in_view(&self, asks: &gtk::Box, hint: &Label) -> InView {
        let Some(bounds) = asks.compute_bounds(&self.scroller) else {
            return InView::Never;
        };
        let hint = hint.compute_bounds(asks).filter(|_| hint.is_visible());
        let height = hint.map_or(bounds.height(), |hint| hint.y());
        InView::of(bounds.y(), height, self.scroller.height() as f32)
    }

    /// Scrolls to the approval that a yes didn't count for, once GTK has measured it: to its start, or to
    /// why it can't be answered here. Until something is asked anew or the person scrolls, that stays in
    /// view, not the newest.
    fn show_held(&self) {
        self.at_end.set(false);
        // Nor does GTK's own scrolling count as the person's until then.
        self.scrolls.set(true);
        let me = self.me.clone();
        glib::timeout_add_local_once(SETTLES, move || {
            let Some(view) = me.upgrade() else { return };
            view.scroll_to_held();
            view.scrolls.set(false);
        });
    }

    fn scroll_to_held(&self) {
        let Some((asks, hint, to_hint)) = self.held() else {
            return;
        };
        let by = if to_hint {
            let end = |hint: gtk::graphene::Rect| hint.y() + hint.height();
            let end = hint.compute_bounds(&self.scroller).map(end);
            end.map(|end| end - self.scroller.height() as f32)
        } else {
            asks.compute_bounds(&self.scroller).map(|asks| asks.y())
        };
        let adjustment = self.scroller.vadjustment();
        adjustment.set_value(adjustment.value() + f64::from(by.unwrap_or(0.0)));
    }

    /// The approval that is kept in view as a yes didn't count for it, with its line that says why, and
    /// whether that is what is to be seen.
    fn held(&self) -> Option<(gtk::Box, Label, bool)> {
        let (key, to_hint) = self.held.get()?;
        let rows = self.rows.borrow();
        let (_, row) = rows.iter().find(|(its, _)| *its == key)?;
        let (asks, hint) = row.asks.clone()?;
        // A row made anew has nothing to say yet.
        let to_hint = to_hint && hint.is_visible();
        Some((asks, hint, to_hint))
    }

    /// The widget of the exchange `key`, as it is now.
    fn row(&self, chat: &Rc<Chat>, key: u64) -> Option<Row> {
        let exchanges = chat.exchanges();
        let at = exchanges.iter().position(|e| e.key == key)?;
        let before = at.checked_sub(1).map(|before| &exchanges[before]);
        let asks = exchanges.iter().any(|e| e.approval.is_some() || e.asks);
        let chat = Rc::downgrade(chat);
        let acts = move |act| {
            if let Some(chat) = chat.upgrade() {
                chat.act(key, act);
            }
        };
        let exchange = &exchanges[at];
        let message = messages::in_words(exchange, asks).map(|words| (words, Rc::new(acts) as _));
        Some(exchange_row(exchange, before, &self.me, message))
    }

    fn append(&self, chat: &Rc<Chat>, key: u64) {
        if let Some(row) = self.row(chat, key) {
            self.transcript.append(&row.root);
            self.rows.borrow_mut().push((key, row));
        }
    }

    /// Makes the exchange's widget anew, in its place.
    fn renew(&self, chat: &Rc<Chat>, key: u64) {
        let mut rows = self.rows.borrow_mut();
        if let Some((_, row)) = rows.iter_mut().find(|(k, _)| *k == key)
            && let Some(new) = self.row(chat, key)
        {
            let focused = row.root.state_flags();
            self.transcript
                .insert_child_after(&new.root, Some(&row.root));
            self.transcript.remove(&row.root);
            *row = new;
            // A message was being changed, or its buttons used.
            let edits = chat.by_key(key).is_some_and(|e| e.editing.is_some());
            if focused.contains(gtk::StateFlags::FOCUS_WITHIN) && !edits {
                self.focus();
            }
        }
    }

    /// Keeps the newest in view when what is shown gets taller (only the layout tells whether an
    /// approval's command goes on, and adds the line that says so), the window gets lower, or the
    /// chat has its first layout, unless the person has scrolled up.
    fn stay_at_end(self: &Rc<Self>) {
        let adjustment = self.scroller.vadjustment();
        let at_end = self.at_end.clone();
        adjustment.connect_value_changed(move |shown| {
            at_end.set(shown.value() >= shown.upper() - shown.page_size() - 1.0);
        });
        let weak = Rc::downgrade(self);
        adjustment.connect_changed(move |_| {
            let Some(view) = weak.upgrade() else { return };
            if view.held().is_some() {
                view.show_held();
            } else if view.at_end.get() {
                view.scroll_to_end();
            }
        });
    }

    /// Shows the newest, once GTK has measured it.
    fn scroll_to_end(&self) {
        self.at_end.set(true);
        let me = self.me.clone();
        glib::timeout_add_local_once(SETTLES, move || {
            // Not if the person has scrolled up since, or an approval is to be read.
            if let Some(view) = me.upgrade().filter(|view| view.at_end.get()) {
                let adjustment = view.scroller.vadjustment();
                adjustment.set_value(adjustment.upper() - adjustment.page_size());
            }
        });
    }
}

impl Drop for ChatView {
    fn drop(&mut self) {
        self.let_go();
    }
}

fn hint() -> Label {
    let empty = Label::new(Some(
        "Ask in words: “open the arch wiki”, “what does the error in the terminal say?”",
    ));
    empty.add_css_class("empty");
    empty.set_wrap(true);
    empty.set_xalign(0.0);
    empty
}

/// One request and what came of it: the person's words in a bubble on the right, the agent's
/// steps and answer on the left, open on the sheet. Their places say who speaks, and to the
/// accessibility tree the names of the two groups do. `before` is the exchange over it.
/// `message`: how it stands and what can be done with it, for one that the agent hasn't got.
fn exchange_row(
    exchange: &Exchange,
    before: Option<&Exchange>,
    view: &Weak<ChatView>,
    message: Option<(&str, Acts)>,
) -> Row {
    let (mut doing, mut asks) = (None, None);
    let root = gtk::Box::new(Orientation::Vertical, 10);
    root.add_css_class("exchange");

    let mine = group(4, &spoken_by(exchange));
    mine.add_css_class("mine");
    mine.set_halign(Align::End);
    if let Some(when) = when(exchange, before) {
        let when = Label::new(Some(&when));
        when.add_css_class("when");
        when.set_halign(Align::End);
        mine.append(&when);
    }
    let request = Label::new(Some(&exchange.text));
    request.add_css_class("request");
    request.set_wrap(true);
    request.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    request.set_max_width_chars(44);
    request.set_xalign(0.0);
    request.set_halign(Align::End);
    request.set_selectable(true);
    if !exchange.attached.is_empty() {
        mine.append(&attach::sent(&exchange.attached));
    }
    match (&message, &exchange.editing) {
        (Some((_, acts)), Some(draft)) => mine.append(&messages::editor(draft, acts)),
        _ if exchange.text.is_empty() => {}
        _ => mine.append(&pill::over_label(&request, &exchange.skills)),
    }
    root.append(&mine);
    if let Some((words, acts)) = &message {
        mine.add_css_class("message");
        if exchange.editing.is_none() {
            mine.append(&messages::line(exchange, words, acts));
        }
        return Row { root, asks, doing };
    }

    let agent = group(6, watch::SKYARCH);
    agent.add_css_class("agent");
    agent.set_halign(Align::Fill);
    if !exchange.steps.is_empty() {
        let steps = gtk::Box::new(Orientation::Vertical, 4);
        for step in &exchange.steps {
            steps.append(&step_row(step));
        }
        agent.append(&steps);
    }
    if !exchange.todo.is_empty() {
        agent.append(&todo_box(&exchange.todo, 0..exchange.todo.len()));
    }
    if let Some(approval) = &exchange.approval {
        let (card, hint) = approval_box(approval, view);
        agent.append(&card);
        asks = Some((card, hint));
    }
    if exchange.is_running() {
        let Line {
            root: working,
            words,
        } = Line::new(exchange);
        if exchange.approval.is_some() || exchange.state == State::Waiting {
            // All of it, on two lines if need be: it stays as it is until the row is made anew.
            words.set_ellipsize(gtk::pango::EllipsizeMode::None);
            words.set_wrap(true);
            words.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        }
        doing = Some(words);
        if let Some(id) = exchange.id {
            working.append(&stop_button(id));
        }
        agent.append(&working);
    }
    if let Some(text) = &exchange.answer {
        let answer = Label::new(Some(text));
        answer.add_css_class("answer");
        answer.set_wrap(true);
        answer.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        answer.set_xalign(0.0);
        answer.set_selectable(true);
        agent.append(&answer);
    }
    if exchange.state == State::Done && exchange.answer.is_none() && exchange.steps.is_empty() {
        agent.append(&Line::new(exchange).root);
    }
    for warning in &exchange.warnings {
        agent.append(&step_row(warning));
    }
    // The agent may have gone on under a message before it did anything.
    if agent.first_child().is_some() {
        root.append(&agent);
    }
    Row { root, asks, doing }
}

/// Stops request `id`, whatever it does now.
fn stop_button(id: Id) -> gtk::Button {
    let stop = gtk::Button::with_label("Stop");
    stop.add_css_class("stop");
    stop.set_focus_on_click(false);
    stop.set_valign(Align::Center);
    stop.set_tooltip_text(Some("Stop this request"));
    stop.connect_clicked(move |stop| {
        stop.set_sensitive(false);
        stop.set_label("Stopping…");
        watch::stop(id);
    });
    stop
}

/// A request's action that waits for approval, in its chat: what it is, with Deny and Approve.
/// `view` says whether a click counts. The buttons don't take the keyboard: a key typed in
/// the chat is never an answer (Super+Y and Super+N answer the card over the windows).
fn approval_box(approval: &Approval, view: &Weak<ChatView>) -> (gtk::Box, Label) {
    let card = gtk::Box::new(Orientation::Vertical, 6);
    card.add_css_class("asks");
    let line = |text: &str, class: &str| {
        let label = Label::new(Some(text));
        label.add_css_class(class);
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_xalign(0.0);
        label
    };
    card.append(&line(&said(approval), "action"));
    if let Some(again) = asked_again(approval) {
        card.append(&line(&again, "again"));
    }
    if !approval.detail.is_empty() || !approval.facts.is_empty() {
        let detail = Detail::new(Some(DETAIL_HEIGHT));
        detail.show(approval);
        card.append(&detail.root);
    }
    card.append(&line(&capitalized(&approval.why), "why"));
    let hint = line("", "again");
    hint.set_visible(false);
    let actions = gtk::Box::new(Orientation::Horizontal, 8);
    actions.set_halign(Align::End);
    for (text, approves) in [("Deny", false), ("Approve", true)] {
        let button = gtk::Button::with_label(text);
        button.add_css_class(if approves { "approve" } else { "deny" });
        button.set_focusable(false);
        let (id, view) = (approval.id, view.clone());
        let (asks, hint) = (card.downgrade(), hint.downgrade());
        button.connect_clicked(move |_| {
            let (Some(view), Some(asks), Some(hint)) =
                (view.upgrade(), asks.upgrade(), hint.upgrade())
            else {
                return;
            };
            if view.answers(approves, &asks, &hint) {
                let answer = if approves { Answer::Yes } else { Answer::No };
                watch::decide(id, answer, "pointer", None);
            }
        });
        actions.append(&button);
    }
    card.append(&actions);
    // Under them, so that they stay where they are.
    card.append(&hint);
    (card, hint)
}

/// A step: a mark (an icon) and what was done.
pub fn step_row(step: &Step) -> gtk::Box {
    let row = gtk::Box::new(Orientation::Horizontal, 8);
    row.add_css_class("step");
    row.add_css_class(step.class);
    let mark = icon(step.mark);
    mark.add_css_class("mark");
    mark.set_valign(Align::Start);
    row.append(&mark);
    let label = Label::new(Some(&step.text));
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_xalign(0.0);
    label.set_hexpand(true);
    row.append(&label);
    row
}

/// The agent's list of what is done and what is next: how far it is, and the entries `shown` of it.
pub fn todo_box(todo: &[Step], shown: Range<usize>) -> gtk::Box {
    let root = group(4, "To do");
    root.add_css_class("todo");
    let done = todo.iter().filter(|entry| entry.class == "done").count();
    let far = Label::new(Some(&format!("{done} of {} done", todo.len())));
    far.add_css_class("far");
    far.set_xalign(0.0);
    root.append(&far);
    for entry in &todo[shown] {
        root.append(&step_row(entry));
    }
    root
}

/// A column that the accessibility tree knows by who speaks in it.
fn group(spacing: i32, spoken: &str) -> gtk::Box {
    let group: gtk::Box = glib::Object::builder()
        .property("orientation", Orientation::Vertical)
        .property("spacing", spacing)
        .property("accessible-role", gtk::AccessibleRole::Group)
        .build();
    group.update_property(&[gtk::accessible::Property::Label(spoken)]);
    group
}

/// Where the person asked, if not in a chat: that is news there.
fn asked_from(exchange: &Exchange) -> Option<String> {
    match exchange.actor.as_str() {
        "bus" => None,
        "cli" => Some("in a terminal".to_owned()),
        "voice" => Some("aloud".to_owned()),
        other => Some(format!("from {other}")),
    }
}

/// The line over the person's words: when they were said, once for all that came in the same minute
/// after each other, and always with where, if that wasn't a chat.
fn when(exchange: &Exchange, before: Option<&Exchange>) -> Option<String> {
    let time = &exchange.time;
    match asked_from(exchange) {
        Some(place) => Some(format!("{} · {time}", capitalized(&place))),
        None => before
            .is_none_or(|before| before.time != *time)
            .then(|| time.clone()),
    }
}

/// Who says a request, for the accessibility tree: it always has all that [`when`] may leave out.
fn spoken_by(exchange: &Exchange) -> String {
    match asked_from(exchange) {
        Some(place) => format!("You, {place}, {}", exchange.time),
        None => format!("You, {}", exchange.time),
    }
}

/// What answers in a chat: a chip by the title naming the model, green while it answers, orange
/// while what is sent leaves this computer (a model on another computer, or a harness, which works
/// through its own service), grey without one. The agent's icon sits at the header's start
/// ([`ModelChip::agent_icon`]). The chip opens the picker: the agent (each installed one, and "New
/// agent"), its model (the agent's own list, and "New model" where it can get one)
/// and the effort, where the model takes one (Auto: the model's own), and under them how much of its
/// plan is used, or what it has spent, when there is something to say ([`usage::picker_line`]). The
/// settings icon in its corner opens the settings at the agents, and the two "New …" the page for that.
/// What is picked is the chat's alone; the default for new chats is set there. Choosing a
/// model on another computer is not asked for approval (architecture.md,
/// Choosing a model).
pub struct ModelChip {
    inner: Rc<ChipInner>,
}

struct ChipInner {
    root: gtk::MenuButton,
    content: gtk::Box,
    name: Label,
    menu: gtk::Popover,
    /// The chat's agent, at the header's start.
    icon: gtk::Image,
    /// The agent as last reported.
    agent: RefCell<Agent>,
    /// The chat shown, and the number of the chip's watcher on it.
    chat: RefCell<Option<(Rc<Chat>, u64)>>,
    /// What the picker shows, to rebuild it only on a change.
    listed: RefCell<Option<Listed>>,
    /// What the agents have used, as last reported.
    usage: RefCell<Usage>,
    /// The picker's line about it, on its own: it changes while the picker is in use.
    usage_line: gtk::Box,
}

/// What the picker shows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Listed {
    running: bool,
    agents: Vec<AgentOption>,
    /// skyarch's models, for whether one is on another computer.
    models: Vec<ModelOption>,
    /// What answers in the chat: its own choice, or the defaults.
    choice: Choice,
}

/// The agents' last entry, "New agent".
const NEW: &str = "new";

/// How many models a list may have before it can be searched.
const FEW: usize = 20;

/// A list to choose a model from, by ID, with a search when it is long: a provider of many
/// (OpenRouter) has hundreds of them. See [`shown_model`] for the one it shows as chosen.
pub fn model_select(spoken: &str, models: &[(String, String)], chosen: Option<&str>) -> Select {
    let select = match models.len() > FEW {
        true => Select::searchable(spoken),
        false => Select::new(spoken),
    };
    select.set_choices(models);
    select.choose(shown_model(models, chosen));
    select
}

/// The one of `models` that a list shows as chosen: the first, which is the default, when none is set. None
/// when the one that is set isn't listed any more, as after signing out of its provider: another shown for it
/// would be wrong, and couldn't be picked.
fn shown_model<'a>(models: &'a [(String, String)], chosen: Option<&str>) -> Option<&'a str> {
    let listed = match chosen {
        Some(id) => models.iter().find(|(one, _)| one == id),
        None => models.first(),
    };
    listed.map(|(id, _)| id.as_str())
}

/// A header's icon for an agent: skyarch's mark until told otherwise.
pub fn agent_icon() -> gtk::Image {
    let icon: gtk::Image = glib::Object::builder()
        .property("icon-name", agent_icon_name(watch::SKYARCH))
        .property("pixel-size", 20)
        .property("accessible-role", gtk::AccessibleRole::Img)
        .build();
    icon.update_property(&[gtk::accessible::Property::Label(watch::SKYARCH)]);
    icon.add_css_class("brand");
    icon.add_css_class("agent-icon");
    icon
}

impl ModelChip {
    pub fn new() -> ModelChip {
        let content = gtk::Box::new(Orientation::Horizontal, 6);
        content.add_css_class("model");
        content.add_css_class("off");
        content.set_valign(Align::Center);
        let dot = gtk::Box::new(Orientation::Horizontal, 0);
        dot.add_css_class("dot");
        dot.set_valign(Align::Center);
        content.append(&dot);
        let name = Label::new(Some("No model"));
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name.set_max_width_chars(24);
        content.append(&name);
        let menu = gtk::Popover::new();
        menu.add_css_class("app-menu");
        menu.add_css_class("model-menu");
        menu.add_css_class("picker");
        menu.set_has_arrow(false);
        let root = gtk::MenuButton::new();
        root.add_css_class("model-button");
        root.set_child(Some(&content));
        root.set_popover(Some(&menu));
        root.set_valign(Align::Center);
        root.set_focus_on_click(false);
        let icon = agent_icon();
        let usage_line = gtk::Box::new(Orientation::Vertical, 0);
        usage_line.add_css_class("usage");
        usage_line.set_visible(false);
        let inner = Rc::new(ChipInner {
            root,
            content,
            name,
            menu,
            icon,
            agent: RefCell::default(),
            chat: RefCell::default(),
            listed: RefCell::default(),
            usage: RefCell::default(),
            usage_line,
        });
        inner.refresh();
        // The time left to a reset is as of now.
        let weak = Rc::downgrade(&inner);
        inner.menu.connect_show(move |_| {
            if let Some(inner) = weak.upgrade() {
                inner.show_usage();
            }
        });
        ModelChip { inner }
    }

    pub fn root(&self) -> &gtk::MenuButton {
        &self.inner.root
    }

    /// The chat's agent, for the header's start: it follows the choice.
    pub fn agent_icon(&self) -> &gtk::Image {
        &self.inner.icon
    }

    /// Has the keyboard go to the field of `view` once the picker closes, whatever closed it: GTK leaves it
    /// on the chip, where what the person types is lost.
    pub fn returns_to(&self, view: &Rc<ChatView>) {
        gives_back(&self.inner.root, &self.inner.menu, view);
    }

    /// Shows the agent as the daemon reports it: the agents, their models and the defaults.
    pub fn show(&self, agent: &Agent) {
        *self.inner.agent.borrow_mut() = agent.clone();
        self.inner.refresh();
    }

    /// Shows what the agents have used, as the daemon reports it.
    pub fn show_usage(&self, usage: &Usage) {
        *self.inner.usage.borrow_mut() = usage.clone();
        self.inner.show_usage();
    }

    /// Follows `chat`: what the chip shows and picks is this chat's.
    pub fn show_chat(&self, chat: &Rc<Chat>) {
        let mut shown = self.inner.chat.borrow_mut();
        if shown.as_ref().is_some_and(|(c, _)| Rc::ptr_eq(c, chat)) {
            return;
        }
        if let Some((old, watcher)) = shown.take() {
            old.unwatch(watcher);
        }
        let inner = Rc::downgrade(&self.inner);
        let watcher = chat.watch(move |change| {
            if *change == Change::Agent
                && let Some(inner) = inner.upgrade()
            {
                inner.refresh();
            }
        });
        *shown = Some((chat.clone(), watcher));
        drop(shown);
        self.inner.refresh();
    }
}

/// Has the keyboard go to the field of `view` once `menu` of `chip` closes: GTK leaves it on that button.
fn gives_back(chip: &gtk::MenuButton, menu: &gtk::Popover, view: &Rc<ChatView>) {
    let (chip, view) = (chip.downgrade(), Rc::downgrade(view));
    menu.connect_closed(move |_| {
        let (chip, view) = (chip.clone(), view.clone());
        // GTK gives it to the chip only after it has told of this.
        glib::idle_add_local_full(glib::Priority::HIGH, move || {
            if let (Some(chip), Some(view)) = (chip.upgrade(), view.upgrade()) {
                let on = chip.root().and_then(|root| root.focus());
                if on.is_none_or(|on| on == chip || on.is_ancestor(&chip)) {
                    view.focus();
                }
            }
            glib::ControlFlow::Break
        });
    });
}

impl Drop for ModelChip {
    fn drop(&mut self) {
        if let Some((chat, watcher)) = self.inner.chat.borrow_mut().take() {
            chat.unwatch(watcher);
        }
    }
}

impl ChipInner {
    fn chat(&self) -> Option<Rc<Chat>> {
        self.chat.borrow().as_ref().map(|(chat, _)| chat.clone())
    }

    /// What answers in the chat: its own choice, else the default agent with its defaults.
    fn choice(&self, agent: &Agent) -> Choice {
        answers(self.chat().as_deref(), agent)
    }

    /// Shows what answers in the chat, and rebuilds the picker if what it lists changed.
    fn refresh(self: &Rc<Self>) {
        let agent = self.agent.borrow().clone();
        let wanted = Listed {
            running: agent.running,
            agents: agent.agents.clone(),
            models: agent.models.clone(),
            choice: self.choice(&agent),
        };
        self.show_choice(&agent, &wanted);
        self.root.set_sensitive(agent.running);
        if self.listed.borrow().as_ref() != Some(&wanted) {
            self.fill(&wanted);
            *self.listed.borrow_mut() = Some(wanted);
        }
        self.show_usage();
    }

    /// Shows the picker's line about usage, or takes it away when there is nothing to say.
    fn show_usage(&self) {
        while let Some(child) = self.usage_line.first_child() {
            self.usage_line.remove(&child);
        }
        let line = self.listed.borrow().as_ref().and_then(|listed| {
            let chat = self.chat();
            usage::picker_line(
                &self.usage.borrow(),
                &listed.choice.agent,
                payer(listed),
                chat.as_ref().map(|chat| chat.id.as_str()),
                usage::now(),
            )
        });
        self.usage_line.set_visible(line.is_some());
        if let Some(line) = line {
            self.usage_line.append(&usage_row(&line, 18));
        }
    }

    /// The chip and the header's icon: the model (and effort), and whether it answers.
    fn show_choice(&self, agent: &Agent, listed: &Listed) {
        let choice = &listed.choice;
        let chosen = listed.agents.iter().find(|a| a.id == choice.agent);
        let agent_name = chosen.map_or("skyarch", |a| a.name.as_str()).to_owned();
        self.icon
            .set_icon_name(Some(&agent_icon_name(&choice.agent)));
        self.icon
            .update_property(&[gtk::accessible::Property::Label(&agent_name)]);
        self.icon.set_tooltip_text(Some(&agent_name));
        let harness = chosen.is_some_and(|a| a.is_harness());
        let model = chosen.and_then(|a| {
            choice
                .model
                .as_ref()
                .and_then(|id| a.models.iter().find(|m| &m.id == id))
                .or_else(|| a.model_by_default())
        });
        let (name, answering, remote, server) = if harness {
            let ready = agent.running && chosen.is_some_and(AgentOption::usable);
            let name = model.map_or_else(|| agent_name.clone(), |m| m.name.clone());
            let service = chosen.map_or_else(String::new, |a| a.service(model));
            (
                name,
                ready,
                !model.is_some_and(AgentModel::is_here),
                service,
            )
        } else {
            // skyarch's own: its chosen model, or the one the daemon asks now.
            let model_name = choice.model.clone().unwrap_or_else(|| agent.model.clone());
            let option = listed.models.iter().find(|m| m.name == model_name);
            let remote = option.is_some_and(|m| m.remote)
                || (choice.model.is_none()
                    && listed
                        .models
                        .iter()
                        .any(|m| m.name == agent.active_model && m.remote));
            let named = model.filter(|m| m.id == model_name && !m.name.is_empty());
            let exact = model_name.split_once('/').map_or(&*model_name, |(_, m)| m);
            let shown = short_model(named.map_or(exact, |m| &m.name));
            let answering = agent.running && !agent.model.is_empty();
            let server = option.map_or_else(|| agent.model_server.clone(), |m| m.server.clone());
            (shown, answering, remote, server)
        };
        let effort = choice.effort.as_deref().map(after_model);
        let label = match name.is_empty() {
            true => "No model".to_owned(),
            false => format!("{name}{}", effort.unwrap_or_default()),
        };
        self.name.set_text(&label);
        if answering {
            self.content.remove_css_class("off");
        } else {
            self.content.add_css_class("off");
        }
        if remote {
            self.content.add_css_class("remote");
        } else {
            self.content.remove_css_class("remote");
        }
        let mut tooltip = if !agent.running {
            "The agent isn't running".to_owned()
        } else if harness && !chosen.is_some_and(|a| a.installed) {
            format!("{agent_name} isn't installed")
        } else if chosen.is_some_and(|a| a.off) {
            format!("{agent_name} is turned off")
        } else if harness && !chosen.is_some_and(AgentOption::usable) {
            format!("Sign in to {agent_name} in the settings")
        } else {
            format!("{agent_name} · {label}")
        };
        if remote {
            tooltip.push_str(&format!("\n{}", leaves(&server)));
        }
        self.root.set_tooltip_text(Some(&tooltip));
        let spoken = if remote {
            format!("{agent_name}, {label}: what it sends leaves this computer")
        } else {
            format!("{agent_name}, {label}")
        };
        self.root
            .update_property(&[gtk::accessible::Property::Label(&spoken)]);
    }

    /// Picks `choice` for the chat, keeping the picker as it is (it shows it already).
    fn pick(self: &Rc<Self>, choice: Choice, rebuild: bool) {
        let Some(chat) = self.chat() else { return };
        if !rebuild && let Some(listed) = self.listed.borrow_mut().as_mut() {
            listed.choice = choice.clone();
        }
        watch::set_chat_choice(chat.id.clone(), Some(choice.clone()));
        chat.set_choice(Some(choice));
    }

    /// The picker: agent, model and effort, and in its corner the way to the settings.
    fn fill(self: &Rc<Self>, listed: &Listed) {
        let list = gtk::Box::new(Orientation::Vertical, 4);
        list.add_css_class("picker-body");
        let choice = &listed.choice;
        // One turned off can't be picked, but the chat that has it shows it.
        let installed: Vec<&AgentOption> = listed
            .agents
            .iter()
            .filter(|a| a.installed && (!a.off || a.id == choice.agent))
            .collect();
        let agent = listed.agents.iter().find(|a| a.id == choice.agent);

        let top = gtk::Box::new(Orientation::Horizontal, 8);
        top.add_css_class("top");
        let title = heading("Agent");
        title.set_hexpand(true);
        title.set_valign(Align::Center);
        top.append(&title);
        let manage = skyarch_ui::icon_button("lucide-settings-symbolic", "Agent settings");
        manage.set_action_name(Some("app.show-settings"));
        manage.set_action_target_value(Some(&Page::ANY.to_variant()));
        let popover = self.menu.clone();
        manage.connect_clicked(move |_| popover.popdown());
        top.append(&manage);
        list.append(&top);
        list.append(&self.agent_dropdown(listed, &installed));

        if let Some(agent) = agent {
            if agent.usable() {
                list.append(&heading("Model"));
            }
            if agent.off {
                list.append(&note(&format!(
                    "{}.",
                    agent.error.as_deref().unwrap_or("It is turned off")
                )));
            } else if !agent.usable() {
                list.append(&self.sign_in_row(agent));
            } else if agent.models.is_empty() {
                list.append(&note(match agent.error.as_ref().or(agent.note.as_ref()) {
                    Some(error) => error,
                    None if agent.is_harness() => "It lists no models yet.",
                    None => "No models yet.",
                }));
                let page = Page::of_new_model(agent);
                let get = gtk::Button::with_label("New model…");
                get.add_css_class("sign-in");
                let chip = Rc::downgrade(self);
                get.connect_clicked(move |_| {
                    if let Some(chip) = chip.upgrade() {
                        chip.leave_for(&page);
                    }
                });
                list.append(&get);
            } else {
                list.append(&self.model_select(agent, choice));
                if let Some(missing) = &agent.note {
                    list.append(&note(missing));
                }
                let model = choice
                    .model
                    .as_ref()
                    .and_then(|id| agent.models.iter().find(|m| &m.id == id))
                    .or_else(|| agent.model_by_default());
                let remote = if agent.is_harness() {
                    let away = !model.is_some_and(AgentModel::is_here);
                    away.then(|| {
                        let service = agent.service(model);
                        format!("Requests, screenshots and window text go to {service}.")
                    })
                } else {
                    model
                        .and_then(|m| listed.models.iter().find(|o| o.name == m.id))
                        .filter(|o| o.remote)
                        .map(|o| {
                            format!("Requests, screenshots and window text go to {}.", o.server)
                        })
                };
                if let Some(remote) = remote {
                    let warning = note(&remote);
                    warning.add_css_class("warning");
                    list.append(&warning);
                }
                if let Some(model) = model.filter(|m| !m.efforts.is_empty()) {
                    list.append(&self.effort(model, choice));
                }
            }
        }

        if let Some(old) = self.usage_line.parent().and_downcast::<gtk::Box>() {
            old.remove(&self.usage_line);
        }
        list.append(&self.usage_line);
        self.menu.set_child(Some(&list));
    }

    /// Closes the picker and opens `page` of the settings.
    fn leave_for(&self, page: &str) {
        self.menu.popdown();
        let _ = self
            .root
            .activate_action("app.show-settings", Some(&page.to_variant()));
    }

    /// A signed-out agent: it says so, and leads to its row in the settings, where the person signs in.
    fn sign_in_row(&self, agent: &AgentOption) -> gtk::Box {
        let row = gtk::Box::new(Orientation::Vertical, 8);
        let text = if agent.installed {
            format!("You aren't signed in to {}.", agent.name)
        } else {
            format!("{} isn't installed.", agent.name)
        };
        row.append(&note(&text));
        let button = gtk::Button::with_label(if agent.installed {
            "Sign in…"
        } else {
            "Install…"
        });
        button.add_css_class("sign-in");
        button.set_action_name(Some("app.show-settings"));
        button.set_action_target_value(Some(&Page::agent(&agent.id).to_variant()));
        let popover = self.menu.clone();
        button.connect_clicked(move |_| popover.popdown());
        row.append(&button);
        row
    }

    /// The agents: each installed one with its icon, then "New agent" with a plus.
    fn agent_dropdown(
        self: &Rc<Self>,
        listed: &Listed,
        installed: &[&AgentOption],
    ) -> gtk::DropDown {
        let choice = &listed.choice;
        let new = Page::of_new_agent(&listed.agents);
        let mut ids: Vec<String> = installed.iter().map(|a| a.id.clone()).collect();
        ids.push(NEW.to_owned());
        let names: Vec<(String, String)> = installed
            .iter()
            .map(|a| {
                let name = if a.usable() {
                    a.name.clone()
                } else if a.off {
                    format!("{} · turned off", a.name)
                } else {
                    format!("{} · not signed in", a.name)
                };
                (a.id.clone(), name)
            })
            .collect();
        let first_picks: Vec<Option<String>> = installed.iter().map(|a| a.first_pick()).collect();
        let strings: Vec<&str> = ids.iter().map(String::as_str).collect();
        let model = gtk::StringList::new(&strings);
        let dropdown = gtk::DropDown::new(Some(model), None::<gtk::Expression>);
        let names = Rc::new(names);
        dropdown.set_factory(Some(&agent_rows(&names, None)));
        dropdown.set_list_factory(Some(&agent_rows(&names, Some(&dropdown))));
        dropdown.add_css_class("ui-select");
        skyarch_ui::open_at_chosen(&dropdown);
        dropdown.update_property(&[gtk::accessible::Property::Label("Agent")]);
        if let Some(at) = ids.iter().position(|id| *id == choice.agent) {
            dropdown.set_selected(at as u32);
        }
        let chip = Rc::downgrade(self);
        let current = choice.agent.clone();
        dropdown.connect_selected_notify(move |dropdown| {
            let Some(chip) = chip.upgrade() else { return };
            let at = dropdown.selected() as usize;
            let Some(id) = ids.get(at).cloned() else {
                return;
            };
            if id == NEW {
                chip.leave_for(&new);
                if let Some(at) = ids.iter().position(|i| *i == current) {
                    dropdown.set_selected(at as u32);
                }
                return;
            }
            if id != current {
                // Another agent: its own default model and effort, until others are picked.
                chip.pick(
                    Choice {
                        agent: id,
                        model: first_picks.get(at).cloned().flatten(),
                        effort: None,
                    },
                    true,
                );
            }
        });
        dropdown
    }

    /// The agent's models; the one it answers with selected.
    fn model_select(self: &Rc<Self>, agent: &AgentOption, choice: &Choice) -> gtk::Widget {
        let models: Vec<(String, String)> = agent
            .models
            .iter()
            .map(|m| {
                let name = if agent.is_harness() || m.name.is_empty() {
                    m.label()
                } else {
                    short_model(&m.name)
                };
                (m.id.clone(), name)
            })
            .collect();
        let by_default = || agent.model_by_default().map(|m| m.id.clone());
        let chosen = choice.model.clone().or_else(by_default);
        let select = model_select("Model", &models, chosen.as_deref());
        let (page, chip) = (Page::of_new_model(agent), Rc::downgrade(self));
        select.set_more("+ New model", move || {
            if let Some(chip) = chip.upgrade() {
                chip.leave_for(&page);
            }
        });
        let chip = Rc::downgrade(self);
        let models = agent.models.clone();
        select.connect_chosen(move |id| {
            let Some(chip) = chip.upgrade() else { return };
            // The effort as it is now: the slider may have moved since the picker was made.
            let Some(now) = chip.listed.borrow().as_ref().map(|l| l.choice.clone()) else {
                return;
            };
            if now.model.as_deref() == Some(id) {
                return;
            }
            // Another model may take other efforts: the slider is made again, and an effort it
            // doesn't take goes back to auto.
            let effort = now
                .effort
                .filter(|e| models.iter().any(|m| m.id == id && m.efforts.contains(e)));
            chip.pick(
                Choice {
                    agent: now.agent,
                    model: Some(id.to_owned()),
                    effort,
                },
                true,
            );
        });
        select.root().clone()
    }

    /// The effort: Auto (the model's own), or a level the model takes.
    fn effort(self: &Rc<Self>, model: &AgentModel, choice: &Choice) -> gtk::Box {
        let chip = Rc::downgrade(self);
        let choice = choice.clone();
        effort_control(&model.efforts, choice.effort.as_deref(), move |effort| {
            let Some(chip) = chip.upgrade() else { return };
            // While the slider moves the picker stays: only the chip changes.
            chip.pick(
                Choice {
                    agent: choice.agent.clone(),
                    model: choice.model.clone(),
                    effort,
                },
                false,
            );
        })
    }
}

/// Rows with an agent's icon and name, by the IDs in a list; `names` has the names. Those of the open list
/// of a drop-down (`ticks`) have a tick at the one chosen there, as a list of models has.
fn agent_rows(
    names: &Rc<Vec<(String, String)>>,
    ticks: Option<&gtk::DropDown>,
) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let ticks = ticks.map(|dropdown| dropdown.downgrade());
    let of = ticks.clone();
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let row = gtk::Box::new(Orientation::Horizontal, 8);
        let image = gtk::Image::new();
        image.set_pixel_size(20);
        row.append(&image);
        let name = Label::new(None);
        name.set_xalign(0.0);
        row.append(&name);
        item.set_child(Some(&row));
        if let Some(dropdown) = of.as_ref().and_then(|of| of.upgrade()) {
            name.set_hexpand(true);
            row.append(&skyarch_ui::icon("lucide-check-symbolic"));
            // The row stays when another is chosen.
            let item = item.downgrade();
            dropdown.connect_selected_notify(move |dropdown| {
                if let Some(item) = item.upgrade() {
                    tick(&item, dropdown);
                }
            });
        }
    });
    let names = names.clone();
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let id = item
            .item()
            .and_downcast::<gtk::StringObject>()
            .map(|s| s.string().to_string())
            .unwrap_or_default();
        let (icon_name, text) = if id == NEW {
            ("lucide-plus-symbolic".to_owned(), "New agent".to_owned())
        } else {
            let name = names.iter().find(|(i, _)| *i == id);
            let name = name.map_or(id.clone(), |(_, n)| n.clone());
            (agent_icon_name(&id), name)
        };
        let image = item.child().and_then(|row| row.first_child());
        if let Some(image) = image.and_downcast::<gtk::Image>() {
            if let Some(label) = image.next_sibling().and_downcast::<Label>() {
                label.set_text(&text);
            }
            image.set_icon_name(Some(&icon_name));
        }
        if let Some(dropdown) = ticks.as_ref().and_then(|of| of.upgrade()) {
            tick(item, &dropdown);
        }
    });
    factory
}

/// Shows the tick of a row, its last part, if `dropdown` has it chosen.
fn tick(item: &gtk::ListItem, dropdown: &gtk::DropDown) {
    if let Some(check) = item.child().and_then(|row| row.last_child()) {
        let chosen = item.position() == dropdown.selected();
        check.set_opacity(if chosen { 1.0 } else { 0.0 });
    }
}

/// Which page of the settings the picker leads to, as `skyarch-settings` takes it.
struct Page;

impl Page {
    const ANY: &str = "agents";

    fn agent(id: &str) -> String {
        format!("{} {id}", Page::ANY)
    }

    /// Where an agent is installed: at the first that isn't yet, with the others beside it.
    fn of_new_agent(agents: &[AgentOption]) -> String {
        let missing = agents.iter().find(|a| a.is_harness() && !a.installed);
        missing.map_or_else(|| Page::ANY.to_owned(), |agent| Page::agent(&agent.id))
    }

    /// Where `agent` gets another model: skyarch's own by a download, one with many providers by signing in
    /// to another, the others with a key of the person's.
    fn of_new_model(agent: &AgentOption) -> String {
        match agent {
            own if !own.is_harness() => "local".to_owned(),
            many if many.many_providers() => Page::agent(&many.id),
            _ => "api".to_owned(),
        }
    }
}

/// Who pays for what the chat's choice uses.
fn payer(listed: &Listed) -> Payer {
    let choice = &listed.choice;
    let Some(agent) = listed.agents.iter().find(|a| a.id == choice.agent) else {
        return Payer::Nobody;
    };
    let model = choice
        .model
        .as_deref()
        .or_else(|| agent.model_by_default().map(|m| m.id.as_str()))
        .unwrap_or_default();
    if !agent.is_harness() {
        let remote = listed.models.iter().any(|m| m.name == model && m.remote);
        return if remote { Payer::ByUse } else { Payer::Nobody };
    }
    // One of the person's own is paid with their key, not by the agent's plan.
    if let Some(shared) = agent.models.iter().find(|m| m.id == model && m.shared) {
        return match shared.is_here() {
            true => Payer::Nobody,
            false => Payer::ByUse,
        };
    }
    // A model of another provider is `provider/model`: the agent's plan doesn't cover it.
    let provider = model
        .split_once('/')
        .and_then(|(id, _)| agent.providers.iter().find(|(p, _, _)| p == id));
    match provider {
        // Its last reading is of an account it isn't signed in to any more.
        None if agent.signed_out() => Payer::Nobody,
        None => Payer::Account,
        Some((_, _, Some(url))) if on_this_computer(url) => Payer::Nobody,
        Some(_) => Payer::ByUse,
    }
}

/// Whether a server's address is this computer's own.
fn on_this_computer(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split('/').next().unwrap_or_default();
    host.starts_with("[::1]")
        || host.split(':').next().is_some_and(|name| {
            name == "localhost"
                || name
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
}

/// The warning for what is sent to `server`.
fn leaves(server: &str) -> String {
    format!(
        "What the agent sends to {server} (your requests, screenshots, and the text of the \
         windows it reads) leaves this computer."
    )
}

/// A section's heading in the picker.
pub(super) fn heading(text: &str) -> Label {
    let title = Label::new(Some(text));
    title.add_css_class("heading");
    title.set_halign(Align::Start);
    title
}

/// A line of text in the picker.
fn note(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class("detail");
    label.add_css_class("note");
    label.set_halign(Align::Start);
    label.set_wrap(true);
    label.set_max_width_chars(34);
    label.set_xalign(0.0);
    label
}

/// A quiet icon button for a header.
pub fn header_button(icon_name: &str, tooltip: &str, spoken: &str) -> gtk::Button {
    let button = gtk::Button::new();
    button.set_child(Some(&icon(icon_name)));
    button.add_css_class("hide");
    button.set_valign(Align::Center);
    button.set_tooltip_text(Some(tooltip));
    button.update_property(&[gtk::accessible::Property::Label(spoken)]);
    button.set_focus_on_click(false);
    button
}

/// The name of a model of skyarch's own agent, as people read it: no publisher or folder, file type
/// or quantization. `ggml-org/Qwen3-VL-2B-Instruct-GGUF` is `Qwen3-VL-2B-Instruct`. llama-server
/// names a model it loaded from a file by the file's path, a Windows one included.
pub fn short_model(name: &str) -> String {
    let mut short = name.rsplit(['/', '\\']).next().unwrap_or(name).to_owned();
    for suffix in [".gguf", "-gguf"] {
        if short.to_ascii_lowercase().ends_with(suffix) {
            short.truncate(short.len() - suffix.len());
        }
    }
    // A quantization after the last dash or dot: Q8_0, Q4_K_M, IQ3_XS, F16, BF16.
    if let Some(at) = short.rfind(['-', '.']) {
        let tail = short[at + 1..].to_ascii_uppercase();
        let quantized = ["Q", "IQ", "F", "BF"].iter().any(|p| {
            tail.strip_prefix(p)
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        });
        if quantized {
            short.truncate(at);
        }
    }
    short
}

/// `typed` with `words` before it, in place of `last` if it begins with that.
fn begun(words: &str, last: &str, typed: &str) -> String {
    let own = typed.strip_prefix(last).unwrap_or(typed);
    format!("{words}{}", own.trim_start())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::nth;

    #[test]
    fn an_approval_counts_as_seen_only_whole() {
        // A box of 180 in a view of 200.
        let seen = |from| InView::of(from, 180.0, 200.0);
        assert_eq!(seen(0.0), InView::Whole);
        assert_eq!(seen(20.4), InView::Whole, "cut by rounding only");
        assert_eq!(seen(-30.0), InView::Part, "its text is above");
        assert_eq!(seen(60.0), InView::Part);
        // Scrolled to its start, one as high as the view can be answered; a higher one never.
        assert_eq!(InView::of(0.0, 200.0, 200.0), InView::Whole);
        assert_eq!(InView::of(0.0, 230.0, 200.0), InView::Never);
        assert_eq!(InView::of(-30.0, 230.0, 200.0), InView::Never);
    }

    #[test]
    fn new_agents_and_models_open_where_one_gets_them() {
        let agent = |id: &str, installed| AgentOption {
            id: id.into(),
            installed,
            ..AgentOption::default()
        };
        let own = agent("skyarch", true);
        let codex = agent("codex", false);
        let claude = agent("claude-code", true);
        let listed = [own.clone(), claude.clone(), codex.clone()];
        assert_eq!(Page::of_new_agent(&listed), "agents codex");
        assert_eq!(Page::of_new_agent(&listed[..2]), "agents");
        assert_eq!(Page::of_new_model(&own), "local");
        assert_eq!(Page::of_new_model(&codex), "api");
        assert_eq!(Page::of_new_model(&claude), "api");
        assert_eq!(Page::of_new_model(&agent("pi", true)), "agents pi");
    }

    /// The icon in the picker's corner, and "New agent" after the agents, which is never the one chosen.
    /// Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn the_picker_leads_to_new_agents_and_models() {
        let _theme = crate::usage::gallery::start();
        let chip = ModelChip::new();
        chip.show(&crate::usage::gallery::agents());
        let chat = Chat::new("a".into(), "1".into());
        chip.show_chat(&chat);
        let picker = chip.inner.menu.child().expect("the picker");
        let top = skyarch_ui::picture::find(&picker, "top").expect("its first line");
        let manage = top.last_child().and_downcast::<gtk::Button>();
        let manage = manage.expect("the settings icon");
        assert_eq!(manage.action_name().as_deref(), Some("app.show-settings"));
        assert_eq!(manage.tooltip_text().as_deref(), Some("Agent settings"));
        let agents = top.next_sibling().and_downcast::<gtk::DropDown>();
        let agents = agents.expect("the agents");
        let count = agents.model().expect("a list").n_items();
        let chosen = agents.selected();
        assert_eq!((count, chosen), (3, 1));
        agents.set_selected(count - 1);
        assert_eq!(agents.selected(), chosen);
        assert_eq!(chat.choice(), None, "nothing was picked");

        // The open list has a tick at the one chosen, and no other.
        let window = gtk::Window::new();
        window.set_child(Some(chip.root()));
        window.present();
        chip.inner.menu.popup();
        skyarch_ui::picture::wait(300);
        agents.first_child().and_then(|button| {
            let button = button.downcast::<gtk::ToggleButton>().ok()?;
            button.set_active(true);
            Some(())
        });
        skyarch_ui::picture::wait(300);
        let mut ticks = Vec::new();
        checks(agents.upcast_ref(), &mut ticks);
        assert_eq!(ticks, [0.0, 1.0, 0.0]);
        window.destroy();
    }

    /// How much is seen of each tick in `widget`.
    fn checks(widget: &gtk::Widget, found: &mut Vec<f64>) {
        if let Some(image) = widget.downcast_ref::<gtk::Image>()
            && image.icon_name().as_deref() == Some("lucide-check-symbolic")
        {
            found.push(image.opacity());
        }
        let mut child = widget.first_child();
        while let Some(inside) = child {
            checks(&inside, found);
            child = inside.next_sibling();
        }
    }

    /// What is typed after the picker lands in the field, however it was closed. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn the_picker_gives_the_keyboard_back_to_the_field() {
        use skyarch_ui::picture::wait;

        let _theme = crate::usage::gallery::start();
        let chip = ModelChip::new();
        chip.show(&crate::usage::gallery::agents());
        let chat = Chat::new("a".into(), "1".into());
        chip.show_chat(&chat);
        let view = ChatView::new(Box::new(|_, _, _, _| {}), None);
        view.show_chat(&chat);
        chip.returns_to(&view);
        let window = gtk::Window::new();
        let all = gtk::Box::new(Orientation::Vertical, 0);
        all.append(chip.root());
        all.append(view.root());
        window.set_child(Some(&all));
        window.present();
        wait(300);
        view.type_in("half a sen");
        let in_field = || {
            let focus = gtk::prelude::GtkWindowExt::focus(&window);
            focus.is_some_and(|on| on.is_ancestor(&view.entry))
        };
        let menu = &chip.inner.menu;
        for _ in 0..2 {
            chip.root().grab_focus();
            menu.popup();
            wait(300);
            assert!(!in_field());
            menu.popdown();
            wait(300);
            assert!(in_field());
        }
        assert_eq!(view.typed(), "half a sen");
        window.destroy();
    }

    /// A slash is the developer agent's own while the field is for that, and skyarch's again after. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn a_coding_agent_has_its_own_slashes() {
        use super::super::skills::tests::{skill, there_are};

        let _theme = crate::usage::gallery::start();
        there_are(vec![skill("focus", "Focus mode", true)]);
        let quick = Quick {
            find: Box::new(|_| Vec::new()),
            open: Box::new(|_, _| {}),
            next: Box::new(|| None),
        };
        let view = ChatView::new(
            Box::new(|_, _, _, _| {}),
            Some((quick, Develops::nothing())),
        );
        view.show_chat(&Chat::new("a".into(), "1".into()));
        let marks = || {
            view.entry
                .attributes()
                .is_some_and(|all| !all.attributes().is_empty())
        };
        let lists = || view.quick.as_ref().is_some_and(|quick| quick.is_shown());

        let types = |text: &str| view.type_with_cursor(text);
        types("please /focus now");
        assert!(marks());
        view.toggle_develop();
        assert!(!marks());
        view.toggle_develop();
        assert!(marks());
        types("/fo");
        assert!(lists());
        view.toggle_develop();
        assert!(!lists());
        types("/focus now");
        assert!(!marks() && !lists());
        types("/");
        assert!(!lists());
        view.toggle_develop();
        assert!(lists());
        assert_eq!(view.typed(), "/");
    }

    /// For the developer agent, what is typed goes to that and to nobody else, and it stays where it can't be started.
    /// Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn the_field_for_a_coding_agent_asks_nobody_else() {
        use skyarch_system::agents::InTerminal;

        let _theme = crate::usage::gallery::start();
        let asked = Rc::new(Cell::new(0));
        let started: Rc<RefCell<Vec<(String, String, bool)>>> = Rc::default();
        let quick = Quick {
            find: Box::new(|_| Vec::new()),
            open: Box::new(|_, _| {}),
            next: Box::new(|| None),
        };
        let (starts, fails) = (started.clone(), Rc::new(Cell::new(true)));
        let failing = fails.clone();
        let develops = Develops {
            start: Box::new(move |start| {
                if failing.get() {
                    return Err("No terminal.".into());
                }
                let name = start.developer.name.clone();
                starts
                    .borrow_mut()
                    .push((name, start.task.clone(), start.apart));
                Ok(())
            }),
            ..Develops::nothing()
        };
        let asks = asked.clone();
        let ask: Ask = Box::new(move |_, _, _, _| asks.set(asks.get() + 1));
        let view = ChatView::new(ask, Some((quick, develops)));
        view.show_chat(&Chat::new("a".into(), "1".into()));
        let mut agent = crate::usage::gallery::agents();
        let claude = agent.agents.iter_mut().find(|a| a.id == "claude-code");
        claude.expect("Claude Code").terminal = InTerminal {
            develops: Some(true),
            ..InTerminal::default()
        };
        view.show_agent(&agent);
        let develop = view.develop.clone().expect("the card's");
        let says = || view.entry.placeholder_text().unwrap_or_default();

        view.type_in("a clock");
        assert!(view.set_develops(true) && !view.set_develops(true));
        assert_eq!(says(), "What should Claude Code build?");
        assert!(develop.line.is_visible());
        // Also where there is only one agent, it can be seen and changed, and so can its model.
        assert!(develop.menus().iter().all(|(chip, _)| chip.get_visible()));
        view.develops_for(Aim::Skill(SkillKind::System));
        assert_eq!(says(), "What should the system agent know or do?");
        view.changes_skill(SkillKind::Workflow, "news");
        assert_eq!(says(), "What should be different in it?");
        view.toggle_develop();
        view.toggle_develop();
        assert_eq!(says(), "What should Claude Code build?", "for that once");
        // Without a folder there is none to start in.
        develop.set_folder("/tmp".into());
        view.entry.emit_activate();
        assert_eq!(view.typed(), "a clock", "it stays");
        assert!(view.is_for_develop());
        // Back and there again: it stays too.
        view.toggle_develop();
        assert_eq!(says(), PLACEHOLDER);
        assert!(!develop.line.is_visible());
        view.toggle_develop();
        develop.set_folder("/tmp".into());
        fails.set(false);
        view.entry.emit_activate();
        assert_eq!(view.typed(), "");
        assert!(!view.is_for_develop());
        // Without a word it is only opened.
        view.set_develops(true);
        develop.set_folder("/tmp".into());
        view.entry.emit_activate();
        let claude = |task: &str| ("Claude Code".to_owned(), task.to_owned(), false);
        assert_eq!(*started.borrow(), [claude("a clock"), claude("")]);
        assert_eq!(asked.get(), 0);
        view.type_in("hello");
        view.entry.emit_activate();
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn a_time_is_said_once_a_minute_and_a_place_when_it_is_news() {
        let chat = Chat::new("a".into(), "1".into());
        for (id, actor) in (1..).map(nth).zip(["bus", "bus", "cli", "timer", "bus"]) {
            chat.started(id, "open firefox", actor);
        }
        let mut said = chat.exchanges().clone();
        for (exchange, time) in said
            .iter_mut()
            .zip(["10:58", "10:58", "10:58", "10:59", "10:59"])
        {
            exchange.time = time.into();
        }
        let shown: Vec<Option<String>> = (0..said.len())
            .map(|at| when(&said[at], at.checked_sub(1).map(|before| &said[before])))
            .collect();
        let shown: Vec<Option<&str>> = shown.iter().map(Option::as_deref).collect();
        assert_eq!(
            shown,
            [
                Some("10:58"),
                None,
                Some("In a terminal · 10:58"),
                Some("From timer · 10:59"),
                None,
            ]
        );
        // Who speaks and when is always there to be read out.
        assert_eq!(spoken_by(&said[1]), "You, 10:58");
        assert_eq!(spoken_by(&said[2]), "You, in a terminal, 10:58");
    }

    #[test]
    fn a_model_that_is_gone_isnt_replaced_by_the_first_one() {
        let models = ["xai/grok-5", "openrouter/qwen4"].map(|id| (id.to_owned(), id.to_owned()));
        assert_eq!(shown_model(&models, None), Some("xai/grok-5"));
        let set = Some("openrouter/qwen4");
        assert_eq!(shown_model(&models, set), set);
        assert_eq!(shown_model(&models, Some("anthropic/opus")), None);
        assert_eq!(shown_model(&[], None), None);
    }

    #[test]
    fn the_agents_logos_are_plain_pictures() {
        for logo in [
            include_str!("../../../skyarch-ui/data/icons/scalable/apps/agent-claude-code.svg"),
            include_str!("../../../skyarch-ui/data/icons/scalable/apps/agent-codex.svg"),
            include_str!("../../../skyarch-ui/data/icons/scalable/apps/agent-antigravity.svg"),
            include_str!("../../../skyarch-ui/data/icons/scalable/apps/agent-pi.svg"),
            include_str!("../../../skyarch-ui/data/icons/scalable/apps/agent-opencode-dark.svg"),
            include_str!("../../../skyarch-ui/data/icons/scalable/apps/agent-opencode-light.svg"),
        ] {
            // No script, event handler or reference outside the file.
            for bad in [
                "<script",
                "<foreignObject",
                "<image",
                "<style",
                "href",
                " on",
            ] {
                assert!(!logo.contains(bad), "{bad}");
            }
            assert_eq!(logo.matches("url(").count(), logo.matches("url(#").count());
        }
    }

    #[test]
    fn a_model_on_this_computer_costs_nobody() {
        let agent = |id: &str, providers: &[(&str, &str)]| AgentOption {
            id: id.into(),
            providers: providers
                .iter()
                .map(|(id, url)| ((*id).into(), (*id).into(), Some((*url).into())))
                .collect(),
            ..AgentOption::default()
        };
        let mut listed = Listed {
            running: true,
            agents: vec![
                agent(watch::SKYARCH, &[]),
                agent(
                    "codex",
                    &[
                        ("local", "http://127.0.0.1:8181/v1"),
                        ("office", "https://ai.example.com/v1"),
                    ],
                ),
            ],
            models: [("local/qwen", false), ("anthropic/opus", true)]
                .into_iter()
                .map(|(name, remote)| ModelOption {
                    name: name.into(),
                    server: String::new(),
                    remote,
                    vision: false,
                })
                .collect(),
            choice: Choice::default(),
        };
        let mut pays = |agent: &str, model: &str| {
            listed.choice = Choice {
                agent: agent.into(),
                model: Some(model.into()),
                effort: None,
            };
            payer(&listed)
        };
        assert_eq!(pays("skyarch", "local/qwen"), Payer::Nobody);
        assert_eq!(pays("skyarch", "anthropic/opus"), Payer::ByUse);
        assert_eq!(pays("codex", "gpt-6"), Payer::Account);
        assert_eq!(pays("codex", "local/qwen"), Payer::Nobody);
        assert_eq!(pays("codex", "office/llama"), Payer::ByUse);
        assert_eq!(pays("gone", "x"), Payer::Nobody);
        // Signed out, its account's limits say nothing; another provider's model still costs.
        listed.agents[1].signed_in = Some(false);
        let mut pays = |model: &str| {
            listed.choice.agent = "codex".into();
            listed.choice.model = Some(model.into());
            payer(&listed)
        };
        assert_eq!(pays("gpt-6"), Payer::Nobody);
        assert_eq!(pays("office/llama"), Payer::ByUse);
        assert!(on_this_computer("http://localhost:8181"));
        assert!(on_this_computer("http://[::1]:8181/v1"));
        assert!(!on_this_computer("http://192.168.1.20:8080/v1"));
        assert!(!on_this_computer("https://localhost.example.com"));
    }

    #[test]
    fn model_names_lose_publisher_file_type_and_quantization() {
        assert_eq!(
            short_model("ggml-org/Qwen3-VL-2B-Instruct-GGUF"),
            "Qwen3-VL-2B-Instruct"
        );
        assert_eq!(
            short_model("/models/Qwen3-VL-8B-Instruct-Q4_K_M.gguf"),
            "Qwen3-VL-8B-Instruct"
        );
        assert_eq!(short_model("gemma-3-4b-it-BF16.gguf"), "gemma-3-4b-it");
        assert_eq!(
            short_model(r"G:\models\qwen3-vl-8b\Qwen3VL-8B-Instruct-Q8_0.gguf"),
            "Qwen3VL-8B-Instruct"
        );
        // Names that only look like it keep their end.
        assert_eq!(short_model("Mistral-Small-3.2"), "Mistral-Small-3.2");
        assert_eq!(short_model("qwen3:4b"), "qwen3:4b");
    }

    #[test]
    fn the_beginning_of_a_wish_goes_before_what_is_typed_and_replaces_the_last_one() {
        assert_eq!(begun("draw a: ", "", ""), "draw a: ");
        assert_eq!(begun("draw a: ", "", " in ink"), "draw a: in ink");
        assert_eq!(begun("draw b: ", "draw a: ", "draw a: "), "draw b: ");
        assert_eq!(
            begun("draw b: ", "draw a: ", "draw a: greener"),
            "draw b: greener"
        );
        assert_eq!(begun("", "draw a: ", "draw a: greener"), "greener");
    }
}
