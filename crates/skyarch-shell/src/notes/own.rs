//! What skyarch itself tells the person among the notifications.
//!
//! Only code in the shell can: nothing on a bus leads here, so no program can speak as skyarch. Those of programs never
//! have skyarch's name or its mark (`skyarch_notify::is_ours`).
//!
//! ```ignore
//! notes.put(Own {
//!     key: "restart",
//!     title: "Restart to finish the update".into(),
//!     text: "The kernel is new.".into(),
//!     buttons: vec![
//!         Act::new("Restart…", { let power = power.clone(); move || power.ask_restart() }).stays(),
//!         Act::new("Later", || ()),
//!     ],
//! });
//! // Once it is no longer true:
//! notes.take_back("restart");
//! ```
//!
//! - There is one for each `key`. Another with the same key takes its place, and comes up again. The very same (title,
//!   text and names of buttons) again does nothing, so it can be put whenever something was read, also after the person has
//!   removed it.
//! - It comes up as those of programs do: not during "Do not disturb", on the locked screen or over a fullscreen window.
//! - It stays in the list until a button was pressed (unless that [`Act::stays`]), the person removes it there, or
//!   [`Notes::take_back`]. "Clear all" leaves it, and × on the card only puts the card away.
//! - It is gone when the shell ends: whoever puts it does so again at the start, with [`Notes::put_behind`] if the person
//!   has seen it before.

use std::rc::Rc;
use std::time::Instant;

use skyarch_notify::{Body, Button, From, Note, OWN_IDS, Urgency};

use super::Notes;

/// How many buttons one has at most.
const BUTTONS: usize = 2;

/// A message of skyarch's own.
#[derive(Debug, Clone)]
pub struct Own {
    /// What it is about, such as `updates`.
    pub key: &'static str,
    pub title: String,
    /// Plain text.
    pub text: String,
    /// Two at most.
    pub buttons: Vec<Act>,
}

/// A button, and what a press on it does.
#[derive(Clone)]
pub struct Act {
    label: String,
    does: Rc<dyn Fn()>,
    stays: bool,
}

impl std::fmt::Debug for Act {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(to, "Act({:?})", self.label)
    }
}

impl Act {
    pub fn new(label: &str, does: impl Fn() + 'static) -> Act {
        Act {
            label: label.to_owned(),
            does: Rc::new(does),
            stays: false,
        }
    }

    /// The message stays after a press: what it asks for isn't done by that alone.
    pub fn stays(self) -> Act {
        Act {
            stays: true,
            ..self
        }
    }
}

impl Own {
    fn says_the_same(&self, other: &Own) -> bool {
        let labels = |own: &Own| {
            own.buttons
                .iter()
                .map(|act| act.label.clone())
                .collect::<Vec<_>>()
        };
        self.title == other.title && self.text == other.text && labels(self) == labels(other)
    }

    fn note(&self, id: u32) -> Note {
        let buttons = self.buttons.iter().take(BUTTONS).enumerate();
        Note {
            id,
            from: From::skyarch(),
            title: self.title.clone(),
            body: Body::plain(&self.text),
            picture: None,
            icon: None,
            default: None,
            buttons: buttons
                .map(|(at, act)| Button {
                    key: at.to_string(),
                    label: act.label.clone(),
                })
                .collect(),
            reply: None,
            urgency: Urgency::Normal,
            expires: None,
            resident: true,
            transient: false,
            value: None,
        }
    }
}

impl Notes {
    /// Tells the person something (see the module).
    pub fn put(self: &Rc<Self>, own: Own) {
        if let Some(note) = self.takes_in(own) {
            self.came(note);
            self.refresh();
        }
    }

    /// Tells them the same way, but in the list only: they know of it already.
    pub fn put_behind(self: &Rc<Self>, own: Own) {
        if let Some(note) = self.takes_in(own) {
            let id = note.id;
            self.came(note);
            self.put_down(id);
        }
    }

    /// None if it says the very same as the one before.
    fn takes_in(&self, own: Own) -> Option<Note> {
        let id = {
            let mut all = self.own.borrow_mut();
            let at = all.iter().position(|before| before.key == own.key);
            if at.is_some_and(|at| all[at].says_the_same(&own)) {
                // What a press does may be another.
                all[at.unwrap_or_default()] = own;
                return None;
            }
            let at = match at {
                Some(at) => {
                    all[at] = own.clone();
                    at
                }
                None => {
                    all.push(own.clone());
                    all.len() - 1
                }
            };
            OWN_IDS + at as u32
        };
        Some(own.note(id))
    }

    /// What it said is settled, or not so any more.
    pub fn take_back(self: &Rc<Self>, key: &str) {
        let at = {
            let mut all = self.own.borrow_mut();
            let Some(at) = all.iter().position(|own| own.key == key) else {
                return;
            };
            // Its place stays, as the numbers are those of the places. With no title it is like no other.
            all[at].title.clear();
            at
        };
        self.desk.borrow_mut().gone(OWN_IDS + at as u32);
        self.refresh();
    }

    /// A press on a button of one of them. False if it is a program's.
    pub(super) fn press_own(self: &Rc<Self>, id: u32, key: &str) -> bool {
        let Some(at) = id.checked_sub(OWN_IDS) else {
            return false;
        };
        let act = {
            let all = self.own.borrow();
            let button = key.parse::<usize>().ok();
            let own = all.get(at as usize);
            own.and_then(|own| own.buttons.get(button?).cloned())
        };
        if let Some(act) = act {
            if !act.stays {
                self.dismiss(&[id]);
            } else {
                self.put_down(id);
            }
            (act.does)();
        }
        true
    }

    fn came(&self, note: Note) {
        self.room_changed();
        let ends = self.desk.borrow_mut().came(note, Instant::now());
        self.tell(ends);
        if self.listed.get() > 0 {
            let ends = self.desk.borrow_mut().looked();
            self.tell(ends);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_has_two_buttons_at_most_and_says_who_it_is_from() {
        let own = Own {
            key: "x",
            title: "Title".into(),
            text: "a < b".into(),
            buttons: ["A", "B", "C"].map(|label| Act::new(label, || ())).to_vec(),
        };
        let note = own.note(OWN_IDS);
        assert_eq!(note.buttons.len(), 2);
        assert_eq!(note.body.markup, "a &lt; b");
        assert!(note.from.own);
        let other = Own {
            text: "c".into(),
            ..own.clone()
        };
        assert!(own.says_the_same(&own.clone()) && !own.says_the_same(&other));
    }
}
