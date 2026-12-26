//! A message written while the chat's agent works: how it stands under the person's words, and what they can
//! do with it until the agent has it. The daemon keeps it and hands it over (skyarchd's `messages.rs`); here
//! it is an exchange that waits ([`Exchange::waits`]), and an ordinary one once the agent has it.

use std::rc::Rc;

use async_channel::Sender;
use gtk::prelude::*;
use gtk::{Align, Label, Orientation, gdk, glib};

use super::chat::{Chat, Exchange, State};
use super::pill::Pill;
use super::skills;
use crate::watch::{self, MessageCall, Said, Update, When};

/// What the person does with a message that waits or wasn't sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// They begin to change it.
    Edit,
    /// They typed this so far.
    Draft(String),
    Save,
    Cancel,
    Remove,
    /// Sends one that wasn't, as the newest of its chat.
    Send,
}

/// Does `act` with the exchange `key` of `chat`.
pub fn act(chat: &Rc<Chat>, key: u64, act: Act, updates: &Sender<Update>) {
    let Some(exchange) = chat.by_key(key) else {
        return;
    };
    // One that waits is the daemon's to change; what wasn't sent is here alone.
    let waits = exchange.id.filter(|_| exchange.waits.is_some());
    let call = |call: MessageCall| {
        if let Some(id) = waits {
            watch::message(chat.id.clone(), key, id, call, updates.clone());
        }
    };
    match act {
        Act::Edit => {
            chat.edit(key);
            call(MessageCall::Hold);
        }
        Act::Draft(text) => chat.draft(key, &text),
        Act::Save => {
            let text = exchange.editing.as_deref().unwrap_or_default().trim();
            if !text.is_empty() || !exchange.attached.is_empty() {
                chat.edited(key, Some(text));
                let calls = skills::to_send(text);
                chat.calls(key, &calls);
                call(MessageCall::Change(text.to_owned(), calls));
            }
        }
        Act::Cancel => {
            chat.edited(key, None);
            call(MessageCall::Change(exchange.text, exchange.skills));
        }
        // Once the daemon says that the agent hasn't got it.
        Act::Remove if waits.is_some() => call(MessageCall::Remove),
        Act::Remove => {
            chat.remove(key);
            if !exchange.attached.is_empty() {
                watch::detach(exchange.attached.iter().map(|a| a.number).collect());
            }
        }
        Act::Send => {
            if exchange.state == State::Unsent {
                chat.remove(key);
                let attached = exchange.attached.iter().map(|a| a.number).collect();
                let key = chat.asked_with(&exchange.text, exchange.attached, "bus");
                let calls = skills::to_send(&exchange.text);
                chat.calls(key, &calls);
                let (id, choice) = (chat.id.clone(), chat.choice());
                watch::ask(
                    id,
                    choice,
                    key,
                    Said::Typed(exchange.text),
                    attached,
                    calls,
                    updates.clone(),
                );
            }
        }
    }
}

/// How a message stands, in words; None for one that is the agent's. `asks`: the agent waits for the person,
/// who has to answer that first.
pub fn in_words(exchange: &Exchange, asks: bool) -> Option<&'static str> {
    match (exchange.state, exchange.waits) {
        (State::Unsent, _) => Some("Not sent"),
        (State::Waiting, Some(_)) if asks => Some("Waiting for your answer to the agent first"),
        (State::Waiting, Some(When::Step)) => Some("Waiting for the agent's next step"),
        (State::Waiting, Some(When::End)) => Some("Waiting until the agent is done"),
        _ => None,
    }
}

/// Told what the person does with a message.
pub type Acts = Rc<dyn Fn(Act)>;

/// The line under a message: how it stands, with what can be done about it, which shows while the pointer or
/// the keyboard is on the message.
pub fn line(exchange: &Exchange, words: &str, acts: &Acts) -> gtk::Box {
    let line = gtk::Box::new(Orientation::Horizontal, 4);
    line.add_css_class("message-line");
    line.set_halign(Align::End);
    let mut buttons = vec![("Edit", Act::Edit), ("Remove", Act::Remove)];
    if exchange.state == State::Unsent {
        buttons.insert(0, ("Send", Act::Send));
        line.add_css_class("unsent");
    }
    for (text, act) in buttons {
        line.append(&button(text, act, acts));
    }
    let words = Label::new(Some(words));
    words.add_css_class("words");
    line.append(&words);
    line
}

/// The field to change a message in, in the place of its words.
pub fn editor(draft: &str, acts: &Acts) -> gtk::Box {
    let editor = gtk::Box::new(Orientation::Vertical, 6);
    editor.add_css_class("message-editor");
    let entry = gtk::Entry::new();
    entry.set_text(draft);
    entry.set_width_chars(36);
    entry.update_property(&[gtk::accessible::Property::Label("Change the message")]);
    let act = acts.clone();
    entry.connect_changed(move |entry| act(Act::Draft(entry.text().into())));
    let act = acts.clone();
    entry.connect_activate(move |_| later(&act, Act::Save));
    // Escape leaves the message as it was, and not the chat.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let act = acts.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key != gdk::Key::Escape {
            return glib::Propagation::Proceed;
        }
        later(&act, Act::Cancel);
        glib::Propagation::Stop
    });
    entry.add_controller(keys);
    entry.connect_map(|entry| {
        entry.grab_focus_without_selecting();
        entry.set_position(-1);
    });
    editor.append(&Pill::over_entry(&entry).root);
    let buttons = gtk::Box::new(Orientation::Horizontal, 4);
    buttons.set_halign(Align::End);
    buttons.append(&button("Cancel", Act::Cancel, acts));
    let save = button("Save", Act::Save, acts);
    save.add_css_class("save");
    buttons.append(&save);
    editor.append(&buttons);
    editor
}

fn button(text: &str, act: Act, acts: &Acts) -> gtk::Button {
    let button = gtk::Button::with_label(text);
    button.set_focus_on_click(false);
    button.set_valign(Align::Center);
    let acts = acts.clone();
    button.connect_clicked(move |_| later(&acts, act.clone()));
    button
}

/// Once GTK is done with the key or click: acting takes away what got it.
fn later(acts: &Acts, act: Act) {
    let acts = acts.clone();
    glib::idle_add_local_once(move || acts(act));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::nth;

    #[test]
    fn how_a_message_stands_is_said_in_words() {
        let chat = Chat::new("1-1".into(), "1".into());
        let key = chat.asked("in blue");
        let said = |asks| in_words(&chat.by_key(key).unwrap(), asks);
        // Asked by itself: as any request.
        assert_eq!(said(false), None);
        chat.sent(key, nth(4));
        chat.waits(key, Some(When::End));
        assert_eq!(said(false), Some("Waiting until the agent is done"));
        chat.waits(key, Some(When::Step));
        assert_eq!(said(false), Some("Waiting for the agent's next step"));
        assert_eq!(
            said(true),
            Some("Waiting for your answer to the agent first")
        );
        chat.unsent(nth(4));
        assert_eq!(said(true), Some("Not sent"));
    }

    #[test]
    fn what_wasnt_sent_is_changed_and_taken_away_here_alone() {
        let (updates, told) = async_channel::unbounded();
        let chat = Chat::new("1-1".into(), "1".into());
        let key = chat.asked("in blue");
        chat.sent(key, nth(4));
        chat.waits(key, Some(When::Step));
        chat.unsent(nth(4));
        let act = |what| act(&chat, key, what, &updates);
        act(Act::Edit);
        act(Act::Draft("  ".into()));
        // Nothing to save.
        act(Act::Save);
        assert!(chat.is_editing());
        act(Act::Draft(" in green ".into()));
        act(Act::Save);
        assert_eq!(chat.by_key(key).unwrap().text, "in green");
        act(Act::Remove);
        assert!(chat.is_empty() && told.is_empty());
    }
}
