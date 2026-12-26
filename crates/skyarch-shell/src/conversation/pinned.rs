//! A pinned chat: a chat opened as an ordinary window, which Hyprland tiles like any other, on the
//! workspace it was pinned on. It shows the same chat as the floating card does, as it changes;
//! asking in either works. Unpinning (its button, or closing the window) closes the window; the
//! chat stays, in the card.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Label, Orientation, glib};

use super::chat::{Change, Chat};
use super::view::{Ask, ChatView, ModelChip, header_button};
use crate::shortcuts;
use crate::usage::Usage;
use crate::watch::Agent;

/// The window's title, for every chat: Hyprland draws it in group bars, outside the window, where a
/// picture for another chat's model would show it. The chat's own title is in the window's header.
const TITLE: &str = "skyarch chat";
/// The window's first size, in layout pixels; Hyprland tiles it as it likes.
const SIZE: (i32, i32) = (480, 760);

pub struct Pinned {
    window: ApplicationWindow,
    chat: Rc<Chat>,
    watcher: u64,
    model: ModelChip,
    /// Kept for as long as the window shows the chat.
    view: Rc<ChatView>,
}

impl Pinned {
    /// Opens `chat` as a window. `unpin` is called when the person unpins it or closes it.
    pub fn new(app: &Application, chat: &Rc<Chat>, ask: Ask, unpin: Rc<dyn Fn()>) -> Pinned {
        let window = ApplicationWindow::new(app);
        window.set_title(Some(TITLE));
        window.add_css_class("conversation-host");
        window.add_css_class("window");
        window.set_default_size(SIZE.0, SIZE.1);

        let root = gtk::Box::new(Orientation::Vertical, 0);
        root.add_css_class("conversation");
        let header = gtk::Box::new(Orientation::Horizontal, 8);
        header.add_css_class("header");
        let model = ModelChip::new();
        model.show_chat(chat);
        header.append(model.agent_icon());
        let title = Label::new(None);
        title.add_css_class("title");
        title.set_hexpand(true);
        title.set_halign(Align::Start);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        header.append(&title);
        header.append(model.root());
        let unpin_button = header_button("lucide-pin-off-symbolic", "", "Unpin this chat");
        shortcuts::follow(&unpin_button, |unpin| {
            let keys = shortcuts::said("conversation");
            let card = keys.unwrap_or_else(|| "the conversation".into());
            unpin.set_tooltip_text(Some(&format!("Unpin · the chat stays in {card}")));
        });
        header.append(&unpin_button);
        root.append(&header);
        let view = ChatView::new(ask, None);
        view.show_chat(chat);
        root.append(view.root());
        model.returns_to(&view);
        window.set_child(Some(&root));
        if let Some(picker) = model.root().popover() {
            let weak = Rc::downgrade(&view);
            picker.connect_closed(move |_| {
                if let Some(view) = weak.upgrade() {
                    view.uncovered();
                }
            });
        }

        // A screen reader names the window by its chat.
        let named = |window: &ApplicationWindow, title: &Label, chat: &Chat| {
            let name = chat.title();
            title.set_text(&name);
            window.update_property(&[gtk::accessible::Property::Label(&name)]);
        };
        named(&window, &title, chat);
        let (surface, label, watched) = (window.clone(), title.clone(), Rc::downgrade(chat));
        let watcher = chat.watch(move |change| {
            if *change == Change::Title
                && let Some(chat) = watched.upgrade()
            {
                named(&surface, &label, &chat);
            }
        });

        let unpinned = unpin.clone();
        unpin_button.connect_clicked(move |_| unpinned());
        window.connect_close_request(move |_| {
            unpin();
            glib::Propagation::Stop
        });
        window.present();
        view.focus();
        Pinned {
            window,
            chat: chat.clone(),
            watcher,
            model,
            view,
        }
    }

    /// The name of the chat it shows.
    pub fn chat_id(&self) -> &str {
        &self.chat.id
    }

    pub fn is_active(&self) -> bool {
        self.window.is_active()
    }

    pub fn view(&self) -> &ChatView {
        &self.view
    }

    /// Calls `typed` whenever the text in its field changes.
    pub fn connect_typed(&self, typed: impl Fn() + 'static) {
        self.view.connect_typed(typed);
    }

    /// Brings the window forward.
    pub fn present(&self) {
        self.window.present();
    }

    pub fn show_model(&self, agent: &Agent) {
        self.model.show(agent);
        self.view.show_agent(agent);
    }

    pub fn show_usage(&self, usage: &Usage) {
        self.model.show_usage(usage);
    }

    /// Closes the window; the chat stays.
    pub fn close(self) {
        self.chat.unwatch(self.watcher);
        self.window.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::super::card::{Actions, Card, Told};
    use super::super::develop::Develops;
    use super::super::progress::Progress;
    use super::super::quick::Quick;
    use super::*;
    use crate::runs::nth;

    /// Every tooltip in `widget`, popovers' included.
    fn tooltips(widget: &gtk::Widget, found: &mut Vec<String>) {
        found.extend(widget.tooltip_text().map(String::from));
        let mut child = widget.first_child();
        while let Some(inside) = child {
            tooltips(&inside, found);
            child = inside.next_sibling();
        }
    }

    /// Tooltips are surfaces of their own, and Hyprland draws windows' titles: a picture for
    /// another chat's model would show both. Needs a display, as the gallery's pictures do.
    #[test]
    #[ignore = "needs a display"]
    fn no_tooltip_or_window_title_has_a_chats_words() {
        gtk::init().expect("a display");
        let app = Application::new(None::<&str>, gtk::gio::ApplicationFlags::NON_UNIQUE);
        app.register(gtk::gio::Cancellable::NONE).expect("an app");
        let ask = || -> Ask { Box::new(|_, _, _, _| {}) };
        let chats = ["first", "second"].map(|id| Chat::new(id.into(), "1".into()));
        let pinned = Pinned::new(&app, &chats[0], ask(), Rc::new(|| {}));
        // Named after the window is open, as by a chat's first request.
        for (id, chat) in (1..).map(nth).zip(&chats) {
            chat.asked("aardvark burrows");
            chat.started(id, "aardvark burrows", "bus");
            chat.finished(id, true, "{}");
            assert!(chat.title().contains("aardvark"));
        }
        assert_eq!(pinned.window.title().as_deref(), Some("skyarch chat"));

        let quick = Quick {
            find: Box::new(|_| Vec::new()),
            open: Box::new(|_, _| {}),
            next: Box::new(|| None),
        };
        let actions = Actions {
            select: Box::new(|_| {}),
            close: Box::new(|_| {}),
            new: Box::new(|| {}),
            pin: Box::new(|| {}),
            moved: Rc::new(|_| {}),
            uncovered: Box::new(|| {}),
        };
        let card = Card::new(&app, ask(), (quick, Develops::nothing()), actions, None);
        card.show_chats(&chats, &chats[0], &|_| Told {
            pinned: true,
            unread: None,
        });
        let progress = Progress::new(&app);
        progress.show(
            chats[1].exchanges().last().expect("the request"),
            &Agent::default(),
        );

        let mut found = Vec::new();
        let windows = app.windows();
        assert_eq!(windows.len(), 3);
        for window in windows {
            let title = window.title().unwrap_or_default();
            assert!(!title.contains("aardvark"), "a window's title: {title}");
            tooltips(window.upcast_ref(), &mut found);
        }
        assert!(found.iter().any(|t| t == "Close this chat"), "{found:?}");
        assert!(!found.iter().any(|t| t.contains("aardvark")), "{found:?}");
    }
}
