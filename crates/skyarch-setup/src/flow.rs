//! The pages of a window that asks one thing after the other.

use std::fmt::Debug;

/// A page of one of the windows.
pub trait Page: Copy + Eq + Debug + 'static {
    /// Every page, in order.
    const ALL: &'static [Self];

    /// As the command line, the settings and `ai.skyarch.Install1`'s errors name it.
    fn id(self) -> &'static str;

    /// In a word or two, for the line of steps.
    fn title(self) -> &'static str;

    fn parse(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|page| page.id() == id)
    }
}

/// How a page stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Standing {
    #[default]
    Open,
    Done,
    Skipped,
    /// Nothing can be done on it here and now: without a microphone, or in this version of skyarch.
    Unable,
}

/// The pages of one opening of a window, and where the person is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flow<P> {
    pages: Vec<P>,
    at: usize,
    /// The pages come from, for Back, in order and all before this one: a page passed over on the way
    /// isn't among them.
    before: Vec<usize>,
}

impl<P: Page> Flow<P> {
    /// Through `pages`, from `start`, or the first when that isn't among them. None without any.
    pub fn new(pages: Vec<P>, start: P) -> Option<Flow<P>> {
        let at = pages.iter().position(|page| *page == start).unwrap_or(0);
        (!pages.is_empty()).then_some(Flow {
            pages,
            at,
            before: Vec::new(),
        })
    }

    pub fn pages(&self) -> &[P] {
        &self.pages
    }

    pub fn page(&self) -> P {
        self.pages[self.at]
    }

    /// Which page it is, from 1.
    pub fn number(&self) -> usize {
        self.at + 1
    }

    pub fn is_last(&self) -> bool {
        self.at + 1 == self.pages.len()
    }

    pub fn can_go_back(&self) -> bool {
        self.at > 0
    }

    /// Goes to the next page, but not to those that `pass`: false at the end.
    pub fn advance(&mut self, pass: impl Fn(P) -> bool) -> bool {
        let next = (self.at + 1..self.pages.len()).find(|at| !pass(self.pages[*at]));
        if let Some(next) = next {
            self.before.push(self.at);
            self.at = next;
        }
        next.is_some()
    }

    /// Goes back to the page the person came from, or to the one before this where the window opened
    /// on a later page: false on the first.
    pub fn back(&mut self) -> bool {
        let before = self.before.pop().or_else(|| self.at.checked_sub(1));
        if let Some(before) = before {
            self.at = before;
        }
        before.is_some()
    }

    /// Goes to `page`: false when it isn't one of this opening's.
    pub fn go(&mut self, page: P) -> bool {
        let Some(to) = self.pages.iter().position(|p| *p == page) else {
            return false;
        };
        // Back never leads on: from an earlier page, it goes to those before that.
        self.before.retain(|at| *at < to);
        if to > self.at {
            self.before.push(self.at);
        }
        self.at = to;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Four {
        A,
        B,
        C,
        D,
    }
    use Four::{A, B, C, D};

    impl Page for Four {
        const ALL: &'static [Four] = &[A, B, C, D];

        fn id(self) -> &'static str {
            match self {
                A => "a",
                B => "b",
                C => "c",
                D => "d",
            }
        }

        fn title(self) -> &'static str {
            self.id()
        }
    }

    #[test]
    fn back_goes_where_the_person_came_from() {
        let mut flow = Flow::new(Four::ALL.to_vec(), A).unwrap();
        assert!(!flow.back());
        assert!(flow.advance(|page| page == B));
        assert_eq!((flow.page(), flow.number()), (C, 3));
        assert!(flow.advance(|_| false));
        assert!(flow.is_last());
        assert!(!flow.advance(|_| false));
        assert_eq!(flow.page(), D);
        assert!(flow.back() && flow.page() == C);
        // Not to the one that was passed over.
        assert!(flow.back() && flow.page() == A);
        assert!(!flow.can_go_back());
    }

    #[test]
    fn an_error_can_send_the_person_to_an_earlier_page_and_on_again() {
        let mut flow = Flow::new(Four::ALL.to_vec(), A).unwrap();
        while flow.advance(|_| false) {}
        assert!(flow.go(B));
        assert!(flow.back() && flow.page() == A);
        flow.go(B);
        assert!(flow.advance(|_| false) && flow.page() == C);
        let mut part = Flow::new(vec![B, D], D).unwrap();
        assert!(!part.go(A));
        assert_eq!(part.page(), D);
        assert_eq!(Flow::<Four>::new(Vec::new(), A), None);
    }

    #[test]
    fn a_window_opened_on_a_later_page_has_a_way_back() {
        let mut flow = Flow::new(Four::ALL.to_vec(), C).unwrap();
        assert!(flow.can_go_back());
        assert!(flow.back() && flow.page() == B);
        // On the first page there is nothing to go back to, wherever the person came from.
        let mut flow = Flow::new(Four::ALL.to_vec(), C).unwrap();
        assert!(flow.go(A) && !flow.can_go_back() && !flow.back());
        assert!(flow.go(D) && flow.back() && flow.page() == A);
        assert!(!Flow::new(vec![C], C).unwrap().can_go_back());
    }

    #[test]
    fn nothing_after_the_rest_is_passed_over_ends_it() {
        let mut flow = Flow::new(Four::ALL.to_vec(), B).unwrap();
        assert!(!flow.advance(|_| true));
        assert_eq!(flow.page(), B);
        assert_eq!(Four::parse("c"), Some(C));
        assert_eq!(Four::parse("x"), None);
    }
}
