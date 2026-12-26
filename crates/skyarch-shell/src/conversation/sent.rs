//! Which request makes its view step aside when the daemon takes it up: the one sent last from there, if the
//! person has typed nothing in it since. No other does, whether it comes from a terminal, another program
//! or a skill's schedule: the keys the person is pressing would go to the window behind.

/// Where a request was sent from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum View {
    /// The floating card.
    Card,
    /// The window of the pinned chat with this name.
    Pinned(String),
}

/// The request sent last.
#[derive(Debug, Default)]
pub struct Sent(Option<Request>);

#[derive(Debug)]
struct Request {
    from: View,
    /// Its chat's name, and the chat's own number for it.
    chat: String,
    key: u64,
}

impl Sent {
    /// The exchange `key` of `chat` was asked in `from`, whose field is empty now.
    pub fn asked(&mut self, from: View, chat: &str, key: u64) {
        self.0 = Some(Request {
            from,
            chat: chat.to_owned(),
            key,
        });
    }

    /// The person goes on in `view`, or it shows anew: what was sent from there no longer has it step
    /// aside.
    pub fn goes_on(&mut self, view: &View) {
        self.0.take_if(|sent| sent.from == *view);
    }

    /// The exchange `key` of `chat` was taken up: the view that steps aside for it, if one does.
    pub fn taken_up(&mut self, chat: &str, key: u64) -> Option<View> {
        let sent = self.0.take_if(|sent| sent.chat == chat && sent.key == key);
        sent.map(|sent| sent.from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_steps_its_own_view_aside_once() {
        let pinned = View::Pinned("a".into());
        for from in [View::Card, pinned] {
            let mut sent = Sent::default();
            assert_eq!(sent.taken_up("a", 0), None, "nothing was sent from here");
            sent.asked(from.clone(), "a", 1);
            assert_eq!(sent.taken_up("a", 2), None, "another of the same chat");
            assert_eq!(sent.taken_up("b", 1), None, "one of another chat");
            assert_eq!(sent.taken_up("a", 1), Some(from));
            assert_eq!(sent.taken_up("a", 1), None);
        }
    }

    #[test]
    fn who_types_on_keeps_the_view() {
        let pinned = View::Pinned("a".into());
        let mut sent = Sent::default();
        sent.asked(View::Card, "a", 1);
        sent.goes_on(&pinned);
        assert_eq!(sent.taken_up("a", 1), Some(View::Card), "typed elsewhere");
        sent.asked(View::Card, "a", 2);
        sent.goes_on(&View::Card);
        assert_eq!(sent.taken_up("a", 2), None);
        // Another is sent before the first is taken up.
        sent.asked(View::Card, "a", 3);
        sent.goes_on(&View::Card);
        sent.asked(View::Card, "a", 4);
        assert_eq!(sent.taken_up("a", 3), None);
        assert_eq!(sent.taken_up("a", 4), Some(View::Card));
    }
}
