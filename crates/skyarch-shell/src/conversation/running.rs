//! Which request the progress sheet shows when several run at once, in different chats: of those that
//! still run on the workspace the person is on, the one taken up last.

use std::rc::Rc;

use super::chat::{Chat, Exchange, State};

/// The requests taken up, the latest last: each by its chat's ID and the chat's own number for it.
#[derive(Debug, Default)]
pub struct Running(Vec<(String, u64)>);

impl Running {
    /// The exchange `key` of `chat` was taken up.
    pub fn started(&mut self, chat: &Chat, key: u64) {
        self.0.push((chat.id.clone(), key));
    }

    /// The one to show on `workspace`, with its chat; None when none of its `chats` has one that runs. One
    /// that waits for an approval still runs.
    pub fn shown(&mut self, chats: &[Rc<Chat>], workspace: &str) -> Option<(Rc<Chat>, Exchange)> {
        let find = |(id, key): &(String, u64)| {
            let chat = chats.iter().find(|chat| chat.id == *id)?;
            let exchanges = chat.exchanges();
            let exchange = exchanges.iter().find(|e| e.key == *key)?;
            (exchange.state == State::Working).then(|| (chat.clone(), exchange.clone()))
        };
        // What is over never runs again.
        self.0.retain(|one| find(one).is_some());
        let mut latest = self.0.iter().rev().filter_map(find);
        latest.find(|(chat, _)| chat.workspace == workspace)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::{Id, later, nth};
    use crate::watch::Approval;

    /// Chats, each with a request that runs, taken up in this order; the chats' names are their
    /// requests' words, and the requests' numbers count from 1.
    fn running(names: &[&str]) -> (Running, Vec<Rc<Chat>>) {
        let mut running = Running::default();
        let mut chats = Vec::new();
        for (n, name) in names.iter().enumerate() {
            let chat = Chat::new((*name).into(), "1".into());
            start(&mut running, &chat, nth(n as u32 + 1), name);
            chats.push(chat);
        }
        (running, chats)
    }

    fn start(running: &mut Running, chat: &Chat, id: Id, text: &str) {
        chat.started(id, text, "bus");
        running.started(chat, chat.exchange(id).unwrap().key);
    }

    fn shown(running: &mut Running, chats: &[Rc<Chat>]) -> Option<String> {
        let (chat, exchange) = running.shown(chats, "1")?;
        assert!(chat.exchanges().iter().any(|e| e.key == exchange.key));
        Some(exchange.text)
    }

    #[test]
    fn the_older_one_is_shown_again_when_the_newer_ends_first() {
        let (mut running, chats) = running(&["old", "new"]);
        assert_eq!(shown(&mut running, &chats).as_deref(), Some("new"));
        // The older one's steps don't bring it forward.
        chats[0].step(nth(1), &serde_json::json!({ "said": "Opened Firefox" }));
        assert_eq!(shown(&mut running, &chats).as_deref(), Some("new"));
        chats[1].finished(nth(2), true, "{}");
        let (chat, exchange) = running.shown(&chats, "1").unwrap();
        assert_eq!((&*chat.id, &*exchange.text), ("old", "old"));
        assert_eq!(exchange.steps[0].text, "Opened Firefox");
        chats[0].finished(nth(1), true, "{}");
        assert_eq!(shown(&mut running, &chats), None);
    }

    #[test]
    fn the_newer_one_stays_when_the_older_ends_first() {
        let (mut running, chats) = running(&["old", "new"]);
        chats[0].finished(nth(1), false, "no model");
        assert_eq!(shown(&mut running, &chats).as_deref(), Some("new"));
        chats[1].declined(nth(2), "you asked it to stop");
        assert_eq!(shown(&mut running, &chats), None);
    }

    #[test]
    fn of_three_the_one_taken_up_last_is_shown() {
        for (ends, then) in [
            ([3, 2, 1], [Some("two"), Some("one"), None]),
            ([2, 3, 1], [Some("three"), Some("one"), None]),
            ([1, 3, 2], [Some("three"), Some("two"), None]),
        ] {
            let (mut running, chats) = running(&["one", "two", "three"]);
            for (id, then) in ends.into_iter().zip(then) {
                chats[id - 1].finished(nth(id as u32), true, "{}");
                assert_eq!(shown(&mut running, &chats).as_deref(), then, "{ends:?}");
            }
        }
    }

    #[test]
    fn one_that_waits_for_an_approval_runs() {
        let approval = |request| Approval {
            id: nth(100),
            tier: 1,
            action: "Click".into(),
            target: String::new(),
            why: String::new(),
            detail: String::new(),
            facts: Vec::new(),
            script: String::new(),
            command: String::new(),
            wider: String::new(),
            again: String::new(),
            request: Some(request),
            workspace: "1".into(),
            goal: String::new(),
            timed: false,
            practice: false,
        };
        // The newer one waits: it stays. The older one waits: it's shown once the newer is done.
        for waits in [2, 1] {
            let (mut running, chats) = running(&["old", "new"]);
            for chat in &chats {
                chat.show_approvals(&[approval(nth(waits))]);
            }
            assert_eq!(shown(&mut running, &chats).as_deref(), Some("new"));
            chats[1].finished(nth(2), true, "{}");
            let (_, exchange) = running.shown(&chats, "1").unwrap();
            assert_eq!(exchange.text, "old");
            assert_eq!(exchange.approval.is_some(), waits == 1);
        }
    }

    #[test]
    fn each_workspace_shows_its_own() {
        let mut running = Running::default();
        let chats = [("a", "1"), ("b", "2"), ("c", "2")]
            .map(|(id, workspace)| Chat::new(id.into(), workspace.into()));
        for (n, chat) in chats.iter().enumerate() {
            start(&mut running, chat, nth(n as u32 + 1), &chat.id);
        }
        let mut on = |workspace: &str| {
            let shown = running.shown(&chats, workspace);
            shown.map(|(chat, _)| chat.id.clone())
        };
        assert_eq!(on("7"), None);
        // Those of the others go on, and are there when the person comes.
        assert_eq!(on("1").as_deref(), Some("a"));
        assert_eq!(on("2").as_deref(), Some("c"));
        chats[2].finished(nth(3), true, "{}");
        assert_eq!(running.shown(&chats, "2").unwrap().0.id, "b");
    }

    #[test]
    fn a_daemon_that_starts_again_has_none_of_the_old_ones() {
        let (mut running, chats) = running(&["old", "new"]);
        for chat in &chats {
            assert!(chat.gone(Some(nth(1).run)));
        }
        assert_eq!(shown(&mut running, &chats), None);
        // The new one gives the same numbers, in the same chats.
        start(&mut running, &chats[1], later(1), "after");
        assert_eq!(shown(&mut running, &chats).as_deref(), Some("after"));
        start(&mut running, &chats[0], later(2), "last");
        assert_eq!(shown(&mut running, &chats).as_deref(), Some("last"));
        chats[0].finished(later(2), true, "{}");
        assert_eq!(shown(&mut running, &chats).as_deref(), Some("after"));
    }

    #[test]
    fn two_of_one_chat_and_a_chat_that_is_closed() {
        let (mut running, mut chats) = running(&["one", "two"]);
        // One asked elsewhere goes to the chat in front.
        start(&mut running, &chats[0], nth(3), "from a terminal");

        assert_eq!(
            shown(&mut running, &chats).as_deref(),
            Some("from a terminal")
        );
        chats[0].finished(nth(3), true, "{}");
        assert_eq!(shown(&mut running, &chats).as_deref(), Some("two"));
        chats.pop();
        assert_eq!(shown(&mut running, &chats).as_deref(), Some("one"));
    }
}
