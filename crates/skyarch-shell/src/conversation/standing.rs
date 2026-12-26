//! How a request stands, in a line: a mark and a few words. In its chat and in the progress window alike.
//!
//! No state is told by its colour alone: the words say it too, and what goes on turns, while what was
//! stopped is a ring.

use std::borrow::Cow;

use gtk::prelude::*;
use gtk::{Align, Label, Orientation};

use super::chat::{Exchange, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Asked, and not taken up yet.
    Waiting,
    /// It waits for the person's approval.
    Asking,
    /// It waits for the person's answers to its questions.
    Questions,
    Acting,
    Done,
    Failed,
    /// Ended by the person.
    Stopped,
}

impl Standing {
    pub fn of(exchange: &Exchange) -> Standing {
        match exchange.state {
            State::Waiting | State::Working if exchange.approval.is_some() => Standing::Asking,
            State::Waiting | State::Working if exchange.asks => Standing::Questions,
            State::Waiting => Standing::Waiting,
            State::Working => Standing::Acting,
            State::Done | State::Continued => Standing::Done,
            State::Failed => Standing::Failed,
            State::Declined | State::Unsent => Standing::Stopped,
        }
    }

    fn class(self) -> &'static str {
        match self {
            Standing::Waiting => "waiting",
            Standing::Asking | Standing::Questions => "asking",
            Standing::Acting => "acting",
            Standing::Done => "done",
            Standing::Failed => "failed",
            Standing::Stopped => "stopped",
        }
    }
}

/// How `exchange` stands, in words. One that failed or was stopped says why, in the place of its last step:
/// "Failed." under what failed would say it twice.
pub fn in_words(exchange: &Exchange) -> Cow<'_, str> {
    let end = exchange.end().map(|step| step.brief().text);
    match Standing::of(exchange) {
        Standing::Waiting => "Waiting for the agent…".into(),
        Standing::Asking => "Waiting for your approval…".into(),
        Standing::Questions => "Waiting for your answer…".into(),
        Standing::Acting => exchange.doing().into(),
        Standing::Done => "Done.".into(),
        Standing::Failed => match end {
            Some(why) => format!("Failed. {why}").into(),
            None => "Failed.".into(),
        },
        // It begins with "Stopped" by itself.
        Standing::Stopped => end.map_or("Stopped.".into(), Cow::from),
    }
}

/// The line, to append to.
pub struct Line {
    pub root: gtk::Box,
    pub words: Label,
}

impl Line {
    pub fn new(exchange: &Exchange) -> Line {
        let standing = Standing::of(exchange);
        // The mark stands under those of the steps, and the words under theirs (`.mark` has 4 more).
        let root = gtk::Box::new(Orientation::Horizontal, 12);
        root.add_css_class("standing");
        root.add_css_class(standing.class());
        if standing == Standing::Acting {
            root.append(&skyarch_ui::turning());
        } else {
            let dot = gtk::Box::new(Orientation::Horizontal, 0);
            dot.add_css_class("dot");
            // Beside the first line of what may be several.
            dot.set_valign(if exchange.end().is_some() {
                Align::Start
            } else {
                Align::Center
            });
            root.append(&dot);
        }
        let words = Label::new(Some(&in_words(exchange)));
        words.set_xalign(0.0);
        // In one line, so that what is beside it stays where it is while the words change. Why it ended is told
        // whole.
        if exchange.end().is_some() {
            words.set_wrap(true);
            words.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        } else {
            words.set_ellipsize(gtk::pango::EllipsizeMode::End);
        }
        words.set_hexpand(true);
        root.append(&words);
        Line { root, words }
    }
}

#[cfg(test)]
mod tests {
    use super::super::chat::Chat;
    use super::*;
    use crate::runs::nth;

    #[test]
    fn each_end_has_words_and_a_mark_of_its_own() {
        let chat = Chat::new("a".into(), "1".into());
        let now = |id| {
            let exchange = chat.exchange(nth(id)).expect("the request");
            (Standing::of(&exchange), in_words(&exchange).into_owned())
        };
        for id in 1..=3 {
            chat.started(nth(id), "open firefox", "bus");
        }
        assert_eq!(now(1), (Standing::Acting, "Working…".into()));
        assert_eq!(chat.show_asks(&[nth(1), nth(9)]), [nth(1)]);
        let asks = "Waiting for your answer…";
        assert_eq!(now(1), (Standing::Questions, asks.into()));
        assert!(chat.show_asks(&[nth(1)]).is_empty(), "no news");
        assert_eq!(chat.show_asks(&[]), [nth(1)]);
        chat.finished(nth(1), true, "{}");
        chat.finished(nth(2), false, "no model");
        chat.declined(nth(3), "you declined: Press Enter on kitty");
        assert_eq!(now(1), (Standing::Done, "Done.".into()));
        assert_eq!(now(2), (Standing::Failed, "Failed. No model".into()));
        let why = "Stopped, as you declined: Press Enter on kitty";
        assert_eq!(now(3), (Standing::Stopped, why.into()));
    }
}
