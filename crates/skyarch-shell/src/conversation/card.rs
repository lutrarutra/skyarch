//! The floating card: the chats of the workspace you're on, over everything (the overlay layer),
//! shown and hidden with Super+Space. It has the keyboard while it shows. Asking in it hides
//! it, since it would cover what the agent works on, and so does Escape; a request asked elsewhere doesn't
//! (`sent`). Turning to something else hides it too: a press anywhere outside it, another workspace, a window
//! opened with a shortcut (`away`). What is typed in it stays. Typing also searches apps, settings and files (`quick`).
//!
//! It is as tall as what it shows: the header and the field while the chat is empty. The
//! conversation has it grow upward, up to [`CARD_SIZE`], and suggestions downward, under the field:
//! so neither the field nor the chat moves under the person typing. For that there is always room
//! under the card on the screen ([`Share`]), and it can't be dragged lower. Its surface is always as
//! tall as the card at its tallest with the most suggestions, and only the card (with its shadow)
//! takes clicks: a surface that changed height with every key would jump, Hyprland placing it
//! anew before the frame drawn at the new height arrives. Its bottom, without suggestions, is where
//! a full card in the middle of the screen would end, or higher where these need the room, until it
//! is dragged by its header; then where it was left. It is placed anew whenever it shows and when
//! the screen's scale changes, and is no taller than the screen has room for.
//!
//! Its header: a tab for each chat of the workspace (a pin on the pinned ones, a cross to close
//! one), a button for a new chat, the model chip, a button to pin the chat shown (open it as a
//! window that stays) and one to hide the card. Under it, while the agent is off, a line that says so,
//! with the button that starts it (`start`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Label, Orientation, gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_hypr::{Instance, Monitor};

use super::away::{Away, Elsewhere};
use super::chat::Chat;
use super::develop::Develops;
use super::quick::{NAMES_MAX, Quick};
use super::view::{Ask, BODY_LEAST, BODY_MAX, ChatView, LIST_ONE, ModelChip, header_button};
use crate::cover::{self, Going, Look, Places};
use crate::notes;
use crate::password;
use crate::picture;
use crate::question;
use crate::shortcuts;
use crate::sign::{self, Badge, Sign};
use crate::start;
use crate::usage::Usage;
use crate::watch::Agent;
use skyarch_ui::{self as ui, Size, Tone, Variant, icon};

/// The card's width, and the most height it takes without suggestions, in layout pixels.
const CARD_SIZE: (i32, i32) = (640, 680);
/// The clear space around the card that its shadow falls in (the margin of
/// `.floating .conversation` in theme.css). Clicks there land on the card's surface: an input
/// region that lets them through also keeps popovers from opening.
const CARD_SHADOW: i32 = 40;
/// By when Hyprland has placed the card's surface where it was asked to.
const PLACED: Duration = Duration::from_millis(200);
/// How long showing and hiding take.
const FADE: Duration = Duration::from_millis(140);
/// What a line under the header takes of the chat's height, wrapped, at the usual text size.
const OFFER: f64 = 88.0;
/// The lines of text over and under the transcript (the title, the field, the keys), which take
/// more of it when the text is larger.
const LINES: f64 = 60.0;
/// The room kept under the card for suggestions at the usual text size, where there is as much: two
/// of them under their heading.
const LIST_LEAST: f64 = 150.0;
/// How tall the card can still get, at the usual text size, where more than that is kept: for as many skills as show
/// at once ([`NAMES_MAX`]).
const CARD_LEAST: i32 = 560;
/// What stays free over a card at its tallest.
const EDGE: i32 = 16;

/// What the card's controls ask of the conversation.
pub struct Actions {
    /// Show the chat with this name.
    pub select: Box<dyn Fn(&str)>,
    /// Close the chat with this name.
    pub close: Box<dyn Fn(&str)>,
    /// Start a new chat on this workspace.
    pub new: Box<dyn Fn()>,
    /// Pin the chat shown.
    pub pin: Box<dyn Fn()>,
    /// Where the card was dragged to.
    pub moved: Rc<dyn Fn((i32, i32))>,
    /// Nothing of the card is over the approval any more, some of which nobody could see.
    pub uncovered: Box<dyn Fn()>,
}

/// What a chat's tab says besides its title.
#[derive(Debug, Clone, Copy, Default)]
pub struct Told {
    /// It has a window.
    pub pinned: bool,
    /// It ended while the person was in another, and whether it failed.
    pub unread: Option<bool>,
}

pub struct Card {
    window: ApplicationWindow,
    revealer: gtk::Revealer,
    /// The card itself, without the clear space around it.
    root: gtk::Box,
    tabs: gtk::Box,
    /// Something offered, under the header; empty and hidden otherwise.
    offer: gtk::Box,
    /// That the agent is off, and the button that starts it; hidden while it runs.
    stopped: gtk::Box,
    view: Rc<ChatView>,
    model: ModelChip,
    actions: Rc<Actions>,
    /// Where the person left it: its left and bottom margins, its shadow counted but no suggestions.
    at: Rc<Cell<Option<(i32, i32)>>>,
    /// The room its surface has for suggestions, under it.
    list: Rc<Cell<i32>>,
    away: RefCell<Away>,
    /// It was over an approval when that was last looked at; it stays so while it fades out.
    covers: Cell<bool>,
    /// Since when it goes as the request sent from it was taken up. It keeps the keyboard until it's gone, so
    /// what the person types meanwhile brings it back.
    aside: Cell<Option<Instant>>,
    going: Going,
}

impl Card {
    /// The card, hidden. `at` is where it was left last time: its left and bottom margins.
    pub fn new(
        app: &Application,
        ask: Ask,
        quick: (Quick, Develops),
        actions: Actions,
        at: Option<(i32, i32)>,
    ) -> Rc<Card> {
        let actions = Rc::new(actions);
        let window = ApplicationWindow::new(app);
        window.add_css_class("conversation-host");
        window.add_css_class("floating");
        window.set_title(Some("Conversation"));
        window.init_layer_shell();
        window.set_namespace(Some("skyarch-conversation"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        // As tall as the card at its tallest, whatever it shows now (`only_card`).
        let whole = Share::WHOLE;
        window.set_default_size(FULL_WIDTH, whole.surface());
        let list = Rc::new(Cell::new(whole.list));
        let at = Rc::new(Cell::new(at));

        let root = gtk::Box::new(Orientation::Vertical, 0);
        root.add_css_class("conversation");
        let header = gtk::Box::new(Orientation::Horizontal, 6);
        header.add_css_class("header");
        let model = ModelChip::new();
        header.append(model.agent_icon());
        let tabs: gtk::Box = glib::Object::builder()
            .property("orientation", Orientation::Horizontal)
            .property("spacing", 4)
            .property("accessible-role", gtk::AccessibleRole::TabList)
            .build();
        tabs.add_css_class("tabs");
        tabs.update_property(&[gtk::accessible::Property::Label("Chats on this workspace")]);
        let strip = gtk::ScrolledWindow::new();
        strip.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        strip.set_hexpand(true);
        strip.set_child(Some(&tabs));
        header.append(&strip);
        let new = header_button("lucide-plus-symbolic", "New chat", "New chat");
        header.append(&new);
        header.append(model.root());
        let pin = header_button(
            "lucide-pin-symbolic",
            "Pin · keep this chat open as a window",
            "Pin this chat",
        );
        header.append(&pin);
        let hide = header_button("lucide-x-symbolic", "", "Hide");
        shortcuts::follow(&hide, |hide| {
            hide.set_tooltip_text(Some(&shortcuts::beside("Hide", "conversation")));
        });
        header.append(&hide);
        root.append(&header);
        let offer = gtk::Box::new(Orientation::Vertical, 0);
        offer.add_css_class("offer");
        offer.set_visible(false);
        root.append(&offer);
        let stopped = gtk::Box::new(Orientation::Vertical, 0);
        stopped.add_css_class("offer");
        stopped.set_visible(false);
        root.append(&stopped);
        let view = ChatView::new(ask, Some(quick));
        root.append(view.root());
        model.returns_to(&view);
        view.takes_back_keyboard();

        let revealer = gtk::Revealer::new();
        revealer.set_transition_type(gtk::RevealerTransitionType::Crossfade);
        revealer.set_transition_duration(FADE.as_millis() as u32);
        revealer.set_child(Some(&root));
        revealer.set_valign(Align::End);
        // Suggestions take of the clear room under it what they need, and nothing over them moves.
        revealer.set_margin_bottom(list.get());
        let (above, room) = (revealer.clone(), list.clone());
        view.connect_fitted(move |taken| above.set_margin_bottom((room.get() - taken).max(0)));
        window.set_child(Some(&revealer));
        let card = Rc::new(Card {
            window,
            revealer,
            root,
            tabs,
            offer,
            stopped,
            view,
            model,
            actions,
            at,
            list,
            away: RefCell::default(),
            covers: Cell::default(),
            aside: Cell::default(),
            going: Going::default(),
        });
        // Hidden once the fade out has ended.
        let weak = Rc::downgrade(&card);
        card.revealer
            .connect_child_revealed_notify(move |revealer| {
                if !revealer.is_child_revealed()
                    && !revealer.reveals_child()
                    && let Some(card) = weak.upgrade()
                {
                    card.goes();
                }
            });
        card.fit_screen();
        card.view.follow_super(&card.window);
        let weak = Rc::downgrade(&card);
        only_card(&card.window, &card.revealer, move || {
            if let Some(card) = weak.upgrade() {
                card.look_over();
            }
        });
        let weak = Rc::downgrade(&card);
        let moved = Rc::new(move |to| {
            if let Some(card) = weak.upgrade() {
                card.at.set(Some(to));
                (card.actions.moved)(to);
                // Another height may be left for suggestions.
                card.fit_screen();
                card.look_over_soon();
            }
        });
        draggable(&card.window, header.upcast_ref(), moved);
        if let Some(picker) = card.model.root().popover() {
            let weak = Rc::downgrade(&card);
            // Where it was isn't known any more.
            picker.connect_closed(move |_| {
                if let Some(card) = weak.upgrade() {
                    (card.actions.uncovered)();
                    card.view.uncovered();
                }
            });
        }
        let weak = Rc::downgrade(&card);
        card.window.connect_realize(move |window| {
            let weak = weak.clone();
            if let Some(surface) = window.surface() {
                surface.connect_scale_notify(move |_| {
                    if let Some(card) = weak.upgrade() {
                        card.fit_screen();
                    }
                });
            }
        });
        let weak = Rc::downgrade(&card);
        let escape = gtk::EventControllerKey::new();
        escape.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(card) = weak.upgrade()
            {
                card.hide();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        card.window.add_controller(escape);
        let shortcuts = gtk::EventControllerKey::new();
        shortcuts.set_propagation_phase(gtk::PropagationPhase::Capture);
        let is_super = |key| matches!(key, gdk::Key::Super_L | gdk::Key::Super_R);
        let weak = Rc::downgrade(&card);
        shortcuts.connect_key_pressed(move |keys, key, _, held| {
            let Some(card) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let modifier = keys.current_event().is_some_and(|event| {
                event
                    .downcast_ref::<gdk::KeyEvent>()
                    .is_some_and(|key| key.is_modifier())
            });
            if is_super(key) {
                card.away.borrow_mut().super_pressed();
            } else if !modifier {
                let held = held.contains(gdk::ModifierType::SUPER_MASK);
                card.away.borrow_mut().typed(held);
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(&card);
        shortcuts.connect_key_released(move |_, key, _, _| {
            if is_super(key)
                && let Some(card) = weak.upgrade()
            {
                card.away.borrow_mut().super_let_go(Instant::now());
            }
        });
        card.window.add_controller(shortcuts);
        // An input method's text comes without keys.
        let weak = Rc::downgrade(&card);
        card.view.connect_typed(move || {
            if let Some(card) = weak.upgrade() {
                card.away.borrow_mut().typed(false);
                card.come_back();
            }
        });
        // What is dragged onto the card is let go over it: the button went down elsewhere.
        let weak = Rc::downgrade(&card);
        card.view.connect_dragged(move |over| {
            if let Some(card) = weak.upgrade() {
                card.away.borrow_mut().dragged(over);
            }
        });
        let weak = Rc::downgrade(&card);
        card.window.connect_unmap(move |_| {
            let Some(card) = weak.upgrade() else {
                return;
            };
            card.aside.set(None);
            if card.covers.take() {
                (card.actions.uncovered)();
            }
        });
        let weak = Rc::downgrade(&card);
        hide.connect_clicked(move |_| {
            if let Some(card) = weak.upgrade() {
                card.hide();
            }
        });
        let actions = card.actions.clone();
        new.connect_clicked(move |_| (actions.new)());
        let actions = card.actions.clone();
        pin.connect_clicked(move |_| (actions.pin)());
        card
    }

    /// Calls `came` whenever it has come up.
    pub fn connect_came(&self, came: impl Fn() + 'static) {
        self.window.connect_map(move |_| came());
    }

    /// Calls `typed` whenever the text in its field changes.
    pub fn connect_typed(&self, typed: impl Fn() + 'static) {
        self.view.connect_typed(typed);
    }

    #[cfg(test)]
    pub fn type_in(&self, text: &str) {
        self.view.type_in(text);
    }

    #[cfg(test)]
    pub fn typed(&self) -> String {
        self.view.typed()
    }

    /// Where Hyprland has put it. None while it isn't on the screen.
    #[cfg(test)]
    pub fn on_screen(&self) -> Option<cover::Area> {
        self.places().map(|places| places.card)
    }

    pub fn is_shown(&self) -> bool {
        self.window.is_visible() && self.revealer.reveals_child() && self.aside.get().is_none()
    }

    /// Whether it shows, or something typed now would bring it back.
    pub fn is_up(&self) -> bool {
        self.is_shown() || (self.window.is_visible() && self.aside.get().is_some())
    }

    pub fn show(self: &Rc<Self>) {
        let shown = self.is_shown();
        self.aside.set(None);
        if !shown {
            // With nothing typed for it, the field for programming was for that once.
            self.view.forget_develop();
            self.away.borrow_mut().is_back();
            self.fit_screen();
            self.look_over_soon();
        }
        self.take_keyboard();
        self.window.present();
        // Mapped first, then faded in, so the fade shows.
        let revealer = self.revealer.clone();
        glib::idle_add_local_once(move || revealer.set_reveal_child(true));
        self.view.focus();
    }

    /// Has the keyboard while it shows, but for when the password is asked for, an area is drawn or a
    /// colour picked for a picture, or the person answers the agent's questions: a chat that ends comes
    /// back by itself, and must not take it then. And Hyprland gives the keyboard back only to a layer
    /// that asks for it anew.
    pub fn take_keyboard(&self) {
        self.window.set_keyboard_mode(
            if password::is_up()
                || picture::is_veiled()
                || question::has_keyboard()
                || notes::has_keyboard()
            {
                KeyboardMode::None
            } else {
                KeyboardMode::Exclusive
            },
        );
    }

    pub fn hide(&self) {
        self.aside.set(None);
        self.look_over();
        self.revealer.set_reveal_child(false);
    }

    /// Hides it as the request sent from it was taken up, unless the person types on before it's gone.
    pub fn step_aside(self: &Rc<Self>) {
        let since = Instant::now();
        if self.window.settings().is_gtk_enable_animations() {
            self.hide();
            self.aside.set(Some(since));
            return;
        }
        // Without animations it would be gone at once, and what is typed in the same moment with it: it stays
        // for as long as the fade takes otherwise.
        self.look_over();
        self.aside.set(Some(since));
        let card = Rc::downgrade(self);
        glib::timeout_add_local_once(FADE, move || {
            if let Some(card) = card.upgrade()
                && card.aside.get() == Some(since)
            {
                card.hide();
            }
        });
    }

    /// Something was typed in it: it shows again if it was stepping aside. At once, as the end of the
    /// fade would hide the window.
    fn come_back(self: &Rc<Self>) {
        if self.is_up() && self.aside.take().is_some() {
            self.revealer.set_reveal_child(true);
            self.look_over_soon();
        }
    }

    /// Hides it for what the person turned to: at once, as it keeps the keyboard until it's gone.
    /// Hyprland fades it out.
    pub fn leave(&self) {
        self.aside.set(None);
        self.look_over();
        cover::close_menus(&self.window);
        self.goes();
        self.revealer.set_reveal_child(false);
        // What comes next, giving the keyboard to a window, needs it gone.
        WidgetExt::display(&self.window).sync();
    }

    /// Who is told that the card goes.
    pub fn going(&self) -> &Going {
        &self.going
    }

    fn goes(&self) {
        self.going.tell(&self.window, &self.root);
        self.window.set_visible(false);
    }

    /// Goes away if it lies over some of an approval, and says whether it did. Over one in its own chat are
    /// only its menus.
    pub fn uncover(&self, look: Option<&Look>) -> bool {
        cover::uncover(look, &self.window, &self.root, || {
            if look.is_some_and(|look| look.is_in(&self.window)) {
                cover::close_menus(&self.window);
            } else if self.is_up() {
                // Else it's going already.
                self.leave();
            }
        })
    }

    pub fn view(&self) -> &ChatView {
        &self.view
    }

    /// Whether it hides for what happened elsewhere, while a request is `working` or not.
    /// The person is on `workspace`.
    pub fn leaves(&self, what: &Elsewhere, workspace: &str, working: bool) -> bool {
        if !self.is_up() {
            return false;
        }
        let ours = match what {
            // To answer the window that asks for the password, which may be for what was asked here.
            Elsewhere::Pressed(..) if password::is_up() => return false,
            // To draw an area or pick a colour.
            Elsewhere::Pressed(..) if picture::took_press() => return false,
            Elsewhere::Pressed(..) => {
                match cover::not_elsewhere(self.window.upcast_ref(), &self.root) {
                    Some(ours) => ours,
                    // Hyprland doesn't say where the card is.
                    None => return false,
                }
            }
            _ => Vec::new(),
        };
        self.away
            .borrow_mut()
            .leaves(what, &ours, workspace, working, Instant::now())
    }

    /// Looks whether it is over an approval, and tells when it isn't any more. Not known counts as
    /// over it.
    fn look_over(&self) {
        if !self.is_shown() {
            return;
        }
        let covers = self.places().is_none_or(|places| places.covers());
        if self.covers.replace(covers) && !covers {
            (self.actions.uncovered)();
        }
    }

    /// The same once Hyprland has placed what changed.
    pub fn look_over_soon(self: &Rc<Self>) {
        let card = Rc::downgrade(self);
        glib::timeout_add_local_once(PLACED, move || {
            if let Some(card) = card.upgrade() {
                card.look_over();
            }
        });
    }

    /// The last shortcut was for skyarch itself.
    pub fn was_ours(&self) {
        self.away.borrow_mut().was_ours();
    }

    /// Where the card is and what it popped up, and an approval, if one shows.
    fn places(&self) -> Option<Places> {
        cover::places(self.window.upcast_ref(), &self.root)
    }

    /// Puts it where the person left it, or in the middle, on the monitor with the focus as that is
    /// now, and no taller than it has room for.
    fn fit_screen(&self) {
        let monitor = Instance::find().ok().and_then(|h| focused_monitor(&h));
        let Some(monitor) = monitor else {
            if let Some(at) = self.at.get() {
                place(&self.window, at, self.list.get());
            }
            return;
        };
        let text = ui::text_scale();
        let free = free_size(&monitor);
        let share = Share::of(free.1, text);
        self.window.set_default_size(FULL_WIDTH, share.surface());
        self.list.set(share.list);
        let bottom = match self.at.get() {
            Some(at) => {
                let at = clamp(at, free, &share);
                place(&self.window, at, share.list);
                at.1
            }
            None => {
                let bottom = share.middle(free.1);
                self.window.set_anchor(Edge::Bottom, true);
                self.window.set_margin(Edge::Bottom, bottom - share.list);
                bottom
            }
        };
        // Asked of themselves: the card may not show yet.
        let told = [&self.offer, &self.stopped].map(|line| line.get_visible());
        let told = told.into_iter().filter(|shown| *shown).count() as f64;
        let lines = told * OFFER * text + LINES * (text - 1.0);
        self.view.set_room(
            CARD_SIZE.1 - share.card + lines.round() as i32,
            share.list.min(bottom + CARD_SHADOW),
        );
    }

    /// Offers something in a line under the header. `answered` is told whether the person took it or
    /// sent it away; either way the line goes.
    pub fn show_offer(self: &Rc<Self>, words: &str, answered: impl Fn(bool) + 'static) {
        ui::clear(&self.offer);
        let line = ui::notice(words, Tone::Accent);
        let take = ui::button("Set up", Variant::Solid);
        ui::dress(&take, Variant::Solid, Size::Small);
        take.set_valign(Align::Center);
        line.append(&take);
        let dismiss = ui::icon_button("lucide-x-symbolic", "Not now");
        line.append(&dismiss);
        self.offer.append(&line);
        self.offer.set_visible(true);
        self.fit_screen();
        let answered = Rc::new(answered);
        for (button, taken) in [(take, true), (dismiss, false)] {
            let (this, answered) = (Rc::downgrade(self), answered.clone());
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.offer.set_visible(false);
                    this.fit_screen();
                    if taken {
                        this.hide();
                    }
                }
                answered(taken);
            });
        }
    }

    /// Shows the workspace's chats as tabs, and `active` below them. `told` says more of the chat with
    /// a name.
    pub fn show_chats(&self, chats: &[Rc<Chat>], active: &Rc<Chat>, told: &dyn Fn(&str) -> Told) {
        while let Some(child) = self.tabs.first_child() {
            self.tabs.remove(&child);
        }
        for chat in chats {
            let current = Rc::ptr_eq(chat, active);
            self.tabs
                .append(&self.tab(chat, current, told(&chat.id), chats.len() > 1));
        }
        self.view.show_chat(active);
        self.model.show_chat(active);
    }

    /// A chat's tab: its title (before it a pin when it has a window, and a mark when it ended unread),
    /// and a cross to close it when there is more than one.
    fn tab(&self, chat: &Rc<Chat>, current: bool, told: Told, closable: bool) -> gtk::Box {
        let tab = gtk::Box::new(Orientation::Horizontal, 0);
        tab.add_css_class("tab");
        if current {
            tab.add_css_class("current");
        }
        let title = chat.title();
        let choose = gtk::Button::new();
        choose.add_css_class("choose");
        choose.set_focus_on_click(false);
        let content = gtk::Box::new(Orientation::Horizontal, 6);
        if let Some(failed) = told.unread {
            // As a workspace's mark in the bar.
            let sign = if failed { Sign::Failed } else { Sign::Unread };
            content.append(Badge::of(sign, false, sign::SIZE).widget());
        }
        if told.pinned {
            content.append(&icon("lucide-pin-symbolic"));
        }
        let label = Label::new(Some(&title));
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_max_width_chars(18);
        content.append(&label);
        choose.set_child(Some(&content));
        // No tooltip with the title: it is a surface of its own, which a picture for another
        // chat's model would show (the daemon greys out only this card).
        let spoken = match told.unread {
            Some(false) => format!("{title}, answered, not read yet"),
            Some(true) => format!("{title}, stopped with an error"),
            None => title.clone(),
        };
        choose.update_property(&[gtk::accessible::Property::Label(&spoken)]);
        choose.update_state(&[gtk::accessible::State::Selected(Some(current))]);
        let actions = self.actions.clone();
        let id = chat.id.clone();
        choose.connect_clicked(move |_| (actions.select)(&id));
        tab.append(&choose);
        if closable {
            let close = gtk::Button::new();
            close.set_child(Some(&icon("lucide-x-symbolic")));
            close.add_css_class("close");
            close.set_valign(Align::Center);
            close.set_focus_on_click(false);
            close.set_tooltip_text(Some("Close this chat"));
            close.update_property(&[gtk::accessible::Property::Label(&format!("Close {title}"))]);
            let actions = self.actions.clone();
            let id = chat.id.clone();
            close.connect_clicked(move |_| (actions.close)(&id));
            tab.append(&close);
        }
        tab
    }

    pub fn show_model(&self, agent: &Agent) {
        self.model.show(agent);
        self.view.show_agent(agent);
    }

    /// Says that the agent is `off`, with the button that starts it, or takes that away.
    pub fn show_off(self: &Rc<Self>, off: bool) {
        // Left alone otherwise: the button may be waiting for the agent.
        if self.stopped.get_visible() != off {
            self.stopped.set_visible(off);
            ui::clear(&self.stopped);
            if off {
                self.show_stopped(
                    "The agent is off: it does nothing until you start it.",
                    Tone::Plain,
                );
            }
            self.fit_screen();
        }
    }

    fn show_stopped(self: &Rc<Self>, words: &str, tone: Tone) {
        ui::clear(&self.stopped);
        let line = ui::notice(words, tone);
        let this = Rc::downgrade(self);
        let start = start::button(Variant::Solid, move |why, error| {
            if let Some(this) = this.upgrade() {
                this.show_stopped(why, if error { Tone::Bad } else { Tone::Plain });
            }
        });
        ui::dress(&start, Variant::Solid, Size::Small);
        start.set_valign(Align::Center);
        // The keyboard stays in the field.
        start.set_focus_on_click(false);
        line.append(&start);
        self.stopped.append(&line);
    }

    pub fn show_usage(&self, usage: &Usage) {
        self.model.show_usage(usage);
    }
}

/// Lets clicks above the card through to what is below: the surface's input region is the card
/// and its shadow (`card`), kept so as the card grows and shrinks. Set after each frame is drawn,
/// so it takes effect with the next one: one more is asked for when it changed. `changed` is told.
fn only_card(window: &ApplicationWindow, card: &gtk::Revealer, changed: impl Fn() + 'static) {
    let changed = Rc::new(changed);
    let (window, card) = (window.clone(), card.clone());
    let region = Rc::new(Cell::new(None::<(i32, i32, i32, i32)>));
    // Shown anew: set again, whatever the surface kept.
    let unset = region.clone();
    window.connect_map(move |window| {
        unset.set(None);
        window.queue_draw();
    });
    window.clone().connect_realize(move |_| {
        let Some(clock) = window.frame_clock() else {
            return;
        };
        let (window, card, region) = (window.clone(), card.clone(), region.clone());
        let changed = changed.clone();
        clock.connect_after_paint(move |_| {
            let Some(bounds) = card.compute_bounds(&window) else {
                return;
            };
            let wanted = (
                bounds.x().floor() as i32,
                bounds.y().floor() as i32,
                bounds.width().ceil() as i32,
                bounds.height().ceil() as i32,
            );
            if region.replace(Some(wanted)) == Some(wanted) {
                return;
            }
            if let Some(surface) = window.surface() {
                let (x, y, width, height) = wanted;
                let rectangle = gtk::cairo::RectangleInt::new(x, y, width, height);
                surface.set_input_region(Some(&gtk::cairo::Region::create_rectangle(&rectangle)));
                window.queue_draw();
            }
            changed();
        });
    });
}

/// How far the pointer moves, in layout pixels, before a press on the handle becomes a drag.
const DRAG_THRESHOLD: f64 = 4.0;

/// Moves the floating card with the pointer while its handle is dragged. The pointer's place comes
/// from Hyprland, not from GTK: GTK's coordinates are the card's own, and the card moves under them.
/// A press on a button in the handle stays the button's, and a press elsewhere only becomes a drag
/// once the pointer moves: until then the gesture claims nothing, so clicks work as before.
fn draggable(window: &ApplicationWindow, handle: &gtk::Widget, moved: Rc<dyn Fn((i32, i32))>) {
    struct Drag {
        hyprland: Instance,
        monitor: Monitor,
        share: Share,
        cursor: (f64, f64),
        origin: (i32, i32),
        moving: bool,
    }
    let drag = gtk::GestureDrag::new();
    let current: Rc<RefCell<Option<Drag>>> = Rc::default();
    let last = Rc::new(Cell::new(None::<(i32, i32)>));

    let (card, state, owner) = (window.clone(), current.clone(), handle.clone());
    drag.connect_drag_begin(move |gesture, x, y| {
        state.replace(None);
        if on_button(&owner, x, y) {
            gesture.set_state(gtk::EventSequenceState::Denied);
            return;
        }
        let begun = Instance::find().ok().and_then(|hyprland| {
            let cursor = hyprland.cursor_position().ok()?;
            let monitor = monitor_at(&hyprland, cursor)?;
            let share = Share::of(free_size(&monitor).1, ui::text_scale());
            let origin = origin(&card, &monitor, &share);
            Some(Drag {
                hyprland,
                monitor,
                share,
                cursor,
                origin,
                moving: false,
            })
        });
        match begun {
            Some(begun) => {
                state.replace(Some(begun));
            }
            None => {
                gesture.set_state(gtk::EventSequenceState::Denied);
            }
        }
    });

    let (card, state, at) = (window.clone(), current.clone(), last.clone());
    drag.connect_drag_update(move |gesture, dx, dy| {
        let mut state = state.borrow_mut();
        let Some(drag) = state.as_mut() else { return };
        if !drag.moving {
            if dx.hypot(dy) < DRAG_THRESHOLD {
                return;
            }
            drag.moving = true;
            gesture.set_state(gtk::EventSequenceState::Claimed);
            place(&card, drag.origin, drag.share.list);
            card.set_cursor_from_name(Some("grabbing"));
        }
        let Ok((x, y)) = drag.hyprland.cursor_position() else {
            return;
        };
        let wanted = (
            drag.origin.0 + (x - drag.cursor.0).round() as i32,
            drag.origin.1 - (y - drag.cursor.1).round() as i32,
        );
        let to = clamp(wanted, free_size(&drag.monitor), &drag.share);
        place(&card, to, drag.share.list);
        at.set(Some(to));
    });

    let card = window.clone();
    drag.connect_drag_end(move |_, _, _| {
        card.set_cursor(None);
        if current.take().is_some_and(|drag| drag.moving)
            && let Some(at) = last.take()
        {
            moved(at);
        }
    });
    handle.add_controller(drag);
}

/// Whether `x`,`y` in `handle` is on a button (or something in one) inside it.
fn on_button(handle: &gtk::Widget, x: f64, y: f64) -> bool {
    let mut widget = handle.pick(x, y, gtk::PickFlags::DEFAULT);
    while let Some(current) = widget {
        if &current == handle {
            return false;
        }
        if current.is::<gtk::Button>() {
            return true;
        }
        widget = current.parent();
    }
    false
}

/// The width of the card's surface, shadow included.
const FULL_WIDTH: i32 = CARD_SIZE.0 + 2 * CARD_SHADOW;

/// How a screen's free height is shared out between the card and the suggestions under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Share {
    /// The card at its tallest, without suggestions.
    card: i32,
    /// The most that suggestions take.
    list: i32,
    /// What is kept free under the card for them, wherever it is.
    least: i32,
}

impl Share {
    /// Where there is room for all.
    const WHOLE: Share = Share {
        card: CARD_SIZE.1,
        list: NAMES_MAX,
        least: LIST_ONE,
    };

    /// On a screen with `room` free, with text `text` times as large as usual. What is short goes from
    /// the suggestions first where the chat would have next to nothing, else from the chat: both scroll.
    fn of(room: i32, text: f64) -> Share {
        let lines = (LINES * (text - 1.0)).round() as i32;
        let needed = CARD_SIZE.1 - BODY_MAX + lines + BODY_LEAST;
        let names = (f64::from(NAMES_MAX) * text) as i32;
        let least = ((LIST_LEAST * text) as i32)
            .max(names.min(room - EDGE - CARD_LEAST - lines))
            .min(room - EDGE - needed)
            .max(LIST_ONE);
        let card = CARD_SIZE.1.min(room - EDGE - least);
        Share {
            card,
            list: names.min(room - card),
            least,
        }
    }

    /// The height of the card's surface.
    fn surface(&self) -> i32 {
        self.card + self.list + 2 * CARD_SHADOW
    }

    /// The bottom margin the card starts at: where one at its tallest is in the middle of `room`, or
    /// as much higher as the suggestions need, up to twice as much room under it as over it.
    fn middle(&self, room: i32) -> i32 {
        let rest = room - self.card;
        let under = (rest / 2).max(self.least).max(self.list.min(rest * 2 / 3));
        under - CARD_SHADOW
    }
}

/// Pins the card's bottom left corner `at` (left and bottom margins) in the screen's free area. The
/// surface goes on under it for suggestions, as much as `list`, past the screen's edge if need be.
fn place(window: &ApplicationWindow, at: (i32, i32), list: i32) {
    window.set_anchor(Edge::Top, false);
    window.set_anchor(Edge::Bottom, true);
    window.set_anchor(Edge::Left, true);
    window.set_margin(Edge::Left, at.0);
    window.set_margin(Edge::Bottom, at.1 - list);
}

/// Where the card is, as left and bottom margins: its own once pinned, else centred across, at
/// its bottom margin (or in the middle, where Hyprland centres a surface anchored to nothing).
fn origin(window: &ApplicationWindow, monitor: &Monitor, share: &Share) -> (i32, i32) {
    let (width, height) = free_size(monitor);
    let left = if window.is_anchor(Edge::Left) {
        window.margin(Edge::Left)
    } else {
        (width - window.width()) / 2
    };
    let bottom = if window.is_anchor(Edge::Bottom) {
        window.margin(Edge::Bottom)
    } else {
        (height - window.height()) / 2
    };
    (left, bottom + share.list)
}

/// Keeps the card in a free area of `width` and `height` at its tallest, with some room for
/// suggestions under it: its shadow may go past the edges, the card itself not.
fn clamp(at: (i32, i32), (width, height): (i32, i32), share: &Share) -> (i32, i32) {
    let span = |at: i32, least: i32, size: i32, room: i32| {
        let least = least - CARD_SHADOW;
        at.clamp(least, (room - size - CARD_SHADOW).max(least))
    };
    (
        span(at.0, 0, CARD_SIZE.0, width),
        span(at.1, share.least, share.card, height),
    )
}

/// The width and height of the free area of the monitor on `connector`, else of the one where a new
/// surface shows; None when Hyprland doesn't say.
pub fn free_area(connector: Option<&str>) -> Option<(i32, i32)> {
    let hyprland = Instance::find().ok()?;
    let monitor = match connector {
        Some(name) => hyprland
            .monitors()
            .ok()?
            .into_iter()
            .find(|m| m.name == name),
        None => focused_monitor(&hyprland),
    };
    Some(free_size(&monitor?))
}

/// The size of the monitor's free area (what bars and docks don't keep), in layout pixels.
pub fn free_size(monitor: &Monitor) -> (i32, i32) {
    let [left, top, right, bottom] = monitor.reserved;
    let (mut width, mut height) = (monitor.width, monitor.height);
    if monitor.transform % 2 == 1 {
        // Turned on its side.
        (width, height) = (height, width);
    }
    let width = (f64::from(width) / monitor.scale).round() as i32;
    let height = (f64::from(height) / monitor.scale).round() as i32;
    (width - left - right, height - top - bottom)
}

/// How much is free over `widget` and under it, up to the bar, the dock or the screen's edge. None when Hyprland doesn't
/// say.
pub fn room_around(widget: &impl IsA<gtk::Widget>) -> Option<(i32, i32)> {
    let (top, bottom, name) = cover::top_and_bottom(widget)?;
    let monitors = Instance::find().ok()?.monitors().ok()?;
    let monitor = monitors.into_iter().find(|m| m.name == name.as_str())?;
    let first = monitor.y + monitor.reserved[1];
    Some((top - first, first + free_size(&monitor).1 - bottom))
}

/// The monitor the pointer is on.
fn monitor_at(hyprland: &Instance, (x, y): (f64, f64)) -> Option<Monitor> {
    hyprland.monitors().ok()?.into_iter().find(|m| {
        let (width, height) = (f64::from(m.width) / m.scale, f64::from(m.height) / m.scale);
        let (left, top) = (f64::from(m.x), f64::from(m.y));
        !m.disabled && x >= left && x < left + width && y >= top && y < top + height
    })
}

/// The monitor with the focus, where a new surface shows.
fn focused_monitor(hyprland: &Instance) -> Option<Monitor> {
    hyprland.monitors().ok()?.into_iter().find(|m| m.focused)
}

#[cfg(test)]
mod tests {
    use super::super::search::{Kind, Suggestion, Target};
    use super::super::skills;
    use super::*;

    /// Presses `key` on `widget`, as far as its own controllers see it.
    fn press(widget: &gtk::Widget, key: gtk::gdk::Key) -> bool {
        use gtk::glib::translate::IntoGlib;

        let controllers = widget.observe_controllers();
        let keys = (0..controllers.n_items()).filter_map(|at| {
            controllers
                .item(at)
                .and_downcast::<gtk::EventControllerKey>()
        });
        let none = gtk::gdk::ModifierType::empty();
        keys.into_iter()
            .any(|keys| keys.emit_by_name("key-pressed", &[&key.into_glib(), &0u32, &none]))
    }

    /// Suggestions come under the field and take nothing from what is over them, a message has none, and
    /// Enter in the field asks whatever is suggested. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn suggestions_come_and_go_under_a_field_that_stays() {
        use gtk::gdk::Key;
        use skyarch_ui::picture::{find, wait};

        let _theme = crate::usage::gallery::start();
        let named = |n| skills::tests::skill(&format!("skill-{n}"), &format!("Skill {n}"), true);
        skills::tests::there_are((0..9).map(named).collect());
        let app = Application::new(None::<&str>, gtk::gio::ApplicationFlags::NON_UNIQUE);
        app.register(gtk::gio::Cancellable::NONE).expect("an app");
        let asked: Rc<RefCell<Vec<String>>> = Rc::default();
        let opened = Rc::new(Cell::new(0));
        let (asks, opens) = (asked.clone(), opened.clone());
        let quick = Quick {
            next: Box::new(|| None),
            find: Box::new(|text| {
                if text.is_empty() {
                    return Vec::new();
                }
                let file = |n| Suggestion {
                    kind: Kind::File,
                    title: format!("fire-{n}.txt"),
                    detail: "~/Documents".into(),
                    marks: vec![(0, 4)],
                    target: Target::File {
                        path: "/none".into(),
                        folder: false,
                    },
                };
                (0..6).map(file).collect()
            }),
            open: Box::new(move |_, _| opens.set(opens.get() + 1)),
        };
        let actions = Actions {
            select: Box::new(|_| {}),
            close: Box::new(|_| {}),
            new: Box::new(|| {}),
            pin: Box::new(|| {}),
            moved: Rc::new(|_| {}),
            uncovered: Box::new(|| {}),
        };
        let ask: Ask = Box::new(move |_, text, _, _| asks.borrow_mut().push(text.to_owned()));
        let card = Card::new(&app, ask, (quick, Develops::nothing()), actions, None);
        let part = |class: &str| find(card.window.upcast_ref(), class).expect("a part of the card");
        // Its top and bottom in the surface, which stays where it is.
        let spans = |class: &str| {
            let bounds = part(class).compute_bounds(&card.window).expect("laid out");
            (bounds.y(), bounds.y() + bounds.height())
        };
        let wide = || part("conversation").width();
        let chat_height = || {
            let transcript = part("transcript");
            let scroller = transcript.ancestor(gtk::ScrolledWindow::static_type());
            scroller.expect("it scrolls").height()
        };
        for lines in [0, 2, 60] {
            let chat = Chat::new("a".into(), "1".into());
            if lines > 0 {
                chat.started(crate::runs::nth(1), "tell me", "bus");
                let answer = "A line of it.\n\n".repeat(lines);
                let answer = serde_json::json!({ "answer": answer });
                chat.step(crate::runs::nth(1), &answer);
                chat.finished(crate::runs::nth(1), true, "{}");
            }
            let told = |_: &str| Told {
                pinned: false,
                unread: None,
            };
            card.show_chats(std::slice::from_ref(&chat), &chat, &told);
            card.type_in("");
            card.show();
            wait(700);
            let (before, whole) = (spans("composer"), spans("conversation"));
            let (transcript, width) = (chat_height(), wide());
            card.type_in("fire");
            wait(500);
            let list = part("suggestions-scroller");
            assert!(list.is_visible());
            assert_eq!(spans("composer"), before, "{lines} lines: the field moved");
            assert_eq!(chat_height(), transcript);
            assert_eq!(wide(), width, "{lines} lines: the hints made it wider");
            let now = spans("conversation");
            assert_eq!(now.0, whole.0, "{lines} lines: the top moved");
            assert_eq!(now.1, whole.1 + list.height() as f32, "{lines} lines");
            assert!(spans("suggestions-scroller").0 >= before.1);
            assert!(list.height() <= super::super::quick::LIST_MAX);
            // It ends where one of them does, if there is room for one.
            let rows = part("suggestions").downcast::<gtk::ListBox>().expect("it");
            let ends = (0..).map_while(|at| rows.row_at_index(at)?.compute_bounds(&list));
            let ends: Vec<f32> = ends.map(|row| row.y() + row.height()).collect();
            let at = list.height() as f32;
            assert!(ends[0] > at || ends.contains(&at), "{at} of {ends:?}");
            assert!(now.1 <= card.window.height() as f32);
            // A message: they are gone at once.
            card.type_in("fire is hot");
            assert!(!list.is_visible());
            wait(300);
            assert_eq!(spans("composer"), before);
            assert_eq!(spans("conversation"), whole);
            // The skills take more, and nothing moves for them either.
            card.view.type_with_cursor("/");
            wait(300);
            assert!(list.is_visible());
            assert_eq!(spans("composer"), before, "{lines} lines: the field moved");
            let now = spans("conversation");
            assert_eq!(now, (whole.0, whole.1 + list.height() as f32));
            assert!(now.1 <= card.window.height() as f32);
            println!("{lines} lines: the skills are {} tall", list.height());
            assert!(list.height() <= NAMES_MAX);
        }

        // The button to ask is as tall as the field, with its border.
        let send = part("send");
        let field = send.parent().and_then(|row| row.first_child());
        let field = field.expect("the field");
        let tall = |widget: &gtk::Widget| widget.compute_bounds(&card.window).map(|b| b.height());
        assert_eq!(tall(&field), tall(&send));

        // Down goes to those for what is typed now, though the search was still to come.
        card.type_in("");
        card.type_in("fire");
        // The marks on the skills are over it.
        let entry = field.first_child().and_downcast::<gtk::Entry>();
        let entry = entry.expect("an entry");
        assert!(press(entry.upcast_ref(), Key::Down));
        let list = part("suggestions").downcast::<gtk::ListBox>().expect("it");
        let row = |at| list.row_at_index(at).expect("a suggestion");
        assert!(row(0).has_focus());
        // The next is the list's own; from the first, Up goes back.
        assert!(!press(list.upcast_ref(), Key::Down));
        assert!(press(list.upcast_ref(), Key::Up));
        assert!(entry.focus_child().is_some(), "back in the field");
        // Enter asks what was typed, with suggestions right there.
        assert!(part("suggestions-scroller").is_visible());
        entry.emit_activate();
        assert_eq!(*asked.borrow(), ["fire"]);
        assert_eq!(opened.get(), 0);
        // Only one that was chosen opens.
        card.type_in("fire");
        wait(500);
        row(1).emit_activate();
        assert_eq!((opened.get(), asked.borrow().len()), (1, 1));
        card.window.destroy();
    }

    #[test]
    fn the_card_stays_on_a_screen_that_gets_smaller() {
        // Left near the top of a screen 1200 high at scale 1, or at its bottom edge; then at 1.25, a
        // laptop's at 1.25 and 1.5, at 2 and at 3.
        for text in [1.0, 1.5, 2.0] {
            for height in [1160, 920, 826, 682, 560, 360] {
                let share = Share::of(height, text);
                let kept = |bottom| clamp((400, bottom), (2000, height), &share).1;
                for bottom in [kept(440), kept(-CARD_SHADOW), share.middle(height)] {
                    let under = bottom + CARD_SHADOW;
                    let top = height - under - share.card;
                    let what = format!("{height}, text {text}: {share:?}, {under} under it");
                    assert!(top >= 0, "over the edge: {what}");
                    assert!(under >= share.least, "no room for suggestions: {what}");
                    // The card's surface has room for as many as the screen has.
                    assert!(share.list >= share.least, "{what}");
                    assert!(share.surface() <= height + 2 * CARD_SHADOW, "{what}");
                }
            }
        }
        let share = Share::of(1160, 1.0);
        assert_eq!((share.card, share.list), (CARD_SIZE.1, NAMES_MAX));
        let at = clamp((400, 440), (2000, 1160), &share);
        assert_eq!(at, (400, 440), "there is room");
        let under = share.middle(1160) + CARD_SHADOW;
        assert_eq!(under, NAMES_MAX, "as high as the skills need");
        assert_eq!(
            Share::of(1600, 1.0).middle(1600) + CARD_SHADOW,
            460,
            "in the middle"
        );
        // A screen 1080 high, without the bar: all six, and the chat is a little lower for them.
        let share = Share::of(1041, 1.0);
        assert_eq!(
            (share.card, share.least, share.list),
            (629, NAMES_MAX, NAMES_MAX)
        );
        // On a small one the chat isn't made lower for more than two.
        let share = Share::of(682, 1.0);
        assert_eq!((share.card, share.least), (516, 150));
    }
}
