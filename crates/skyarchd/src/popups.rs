//! Menus that a Qt application shows, whoever opened them.
//!
//! While the application shows one, each key for any of its windows goes to that menu
//! (`QWidgetWindow::handleKeyEvent`), where a letter uses an item, such as Paste. So nothing is sent then,
//! but for keys to the window whose menu it is, when the agent opened it there.
//!
//! A context menu isn't in the application's tree. It is known by what the application says it shows
//! ([`ShownWatch`]). A menu bar's menu lies in its window; a context menu, and any menu in that, lies in
//! none. So whose one is goes by what was done just before it showed: the agent's come after something of its
//! own in that application that can open a menu ([`Popups::acts_in`]), every other is the user's.
//!
//! Only Qt's are followed like this. GTK 3 too gives a menu the keys for every window of its application, but has
//! its context menus in its tree, where they are looked for right before keys are sent (`menus::shares_keys`).
//! The popups of the other toolkits are of one window each. What the agent does with menus, of any toolkit, is
//! in `menus.rs`.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use skyarch_a11y::{A11y, Info, Node, ShownWatch, States};
use skyarch_hypr::{Address, Window};

use crate::controls;
use crate::qt::Stands;

/// The role of what holds a menu's items.
const POPUP: &str = "popup menu";
/// How long after a click or a key a menu may take to show.
const OPENS_WITHIN: Duration = Duration::from_millis(500);
/// How many of the agent's last clicks and keys are kept.
const ACTS_KEPT: usize = 64;

/// The application is too busy to say whether it shows a menu. The user may have opened one, or have
/// clicked for one that shows next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoAnswer;

/// The menus of applications, and what the agent did that may have opened one.
#[derive(Debug)]
pub struct Popups {
    shown: ShownWatch,
    acts: Mutex<Vec<Act>>,
}

/// Something the agent did that can open a menu.
#[derive(Debug, Clone, Copy)]
struct Act {
    window: Address,
    /// The window's process.
    pid: i64,
    began: Instant,
    /// `None` while it goes on.
    ended: Option<Instant>,
}

impl Popups {
    pub fn watch(bus: &A11y) -> skyarch_a11y::Result<Popups> {
        Ok(Popups {
            shown: bus.watch_shown(controls::QT, POPUP)?,
            acts: Mutex::default(),
        })
    }

    /// The agent does something in `window` from now on that can open a menu: a right click, the menu key, a
    /// control with a popup, or anything while a menu of its own is open there.
    pub fn acts_in(&self, window: &Window) {
        let mut acts = self.acts();
        if acts.len() >= ACTS_KEPT {
            acts.remove(0);
        }
        acts.push(Act {
            window: window.address,
            pid: window.pid,
            began: Instant::now(),
            ended: None,
        });
    }

    /// It has.
    pub fn acted(&self) {
        for act in self.acts().iter_mut().filter(|act| act.ended.is_none()) {
            act.ended = Some(Instant::now());
        }
    }

    /// Changes whenever `application` opens or closes a menu: when it is the same, none was since.
    pub fn count(&self, application: &Node) -> u64 {
        self.shown.count(&application.bus)
    }

    /// The menu that `application`, of the process `pid`, shows, if it does.
    pub fn menu(&self, bus: &A11y, application: &Node, pid: i64) -> Result<Option<Menu>, NoAnswer> {
        let nodes = self.shown.latest(&application.bus);
        let open = |node: &Node| match bus.info(node, 0) {
            Ok(info) => Ok(is_open(&info)),
            Err(e) if e.timed_out() => Err(NoAnswer),
            Err(_) => Ok(false),
        };
        let Some((node, at)) = first_open(&nodes, open, || bus.answers(application))? else {
            return Ok(None);
        };
        let role = |node: &Node| Some(bus.info(node, 0).ok()?.role);
        let (window, first) = lies_in(bus.window_of(node), role);
        // One in a context menu may open by itself as the pointer rests: the first one counts.
        let first = nodes.iter().find(|(node, _)| Some(node) == first.as_ref());
        let at = first.map_or(*at, |(_, at)| *at);
        Ok(Some(Menu {
            node: node.clone(),
            window,
            opened_in: opened_in(&self.acts(), pid, at),
        }))
    }

    fn acts(&self) -> MutexGuard<'_, Vec<Act>> {
        self.acts.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The first of `nodes` that is `open`, if one is. `answers` says whether the application does, where none
/// of them had it do so.
fn first_open<T>(
    nodes: &[(Node, T)],
    open: impl Fn(&Node) -> Result<bool, NoAnswer>,
    answers: impl FnOnce() -> bool,
) -> Result<Option<&(Node, T)>, NoAnswer> {
    for shown in nodes {
        if open(&shown.0)? {
            return Ok(Some(shown));
        }
    }
    match !nodes.is_empty() || answers() {
        true => Ok(None),
        false => Err(NoAnswer),
    }
}

/// The window of the process `pid` where one of the agent's `acts` opened what showed at `at`, if one did.
fn opened_in(acts: &[Act], pid: i64, at: Instant) -> Option<Address> {
    let opens = |act: &&Act| {
        act.pid == pid
            && act.began <= at
            && act.ended.is_none_or(|ended| at <= ended + OPENS_WITHIN)
    };
    acts.iter().rev().find(opens).map(|act| act.window)
}

/// A menu that an application shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    /// The one that opened last: the keys go to that.
    pub node: Node,
    /// The window it is of, if that can be told: a menu bar's menu says it, a context menu doesn't.
    window: Option<Node>,
    /// The window where the agent opened it, if it did.
    opened_in: Option<Address>,
}

fn is_open(info: &Info) -> bool {
    info.role == POPUP && info.states.has(States::SHOWING) && !info.states.has(States::DEFUNCT)
}

/// The window of a menu that is somewhere under `top`, a child of its application, or the context menu
/// that it is, or that it opened from.
fn lies_in(
    top: Option<Node>,
    role: impl Fn(&Node) -> Option<String>,
) -> (Option<Node>, Option<Node>) {
    match top.as_ref().and_then(role) {
        Some(role) if role == POPUP => (None, top),
        Some(_) => (top, None),
        None => (None, None),
    }
}

impl Menu {
    /// Whether it says which window it is of.
    pub fn says_window(&self) -> bool {
        self.window.is_some()
    }

    /// Whether it may hang over `window`, which is `frame` in the tree: only a menu bar's that says it is in
    /// another one doesn't.
    pub fn may_be_over(&self, window: Address, frame: Option<&Node>) -> bool {
        match (&self.window, frame, self.opened_in) {
            (Some(its), Some(frame), _) => its == frame,
            (None, _, Some(opened_in)) => opened_in == window,
            _ => true,
        }
    }

    /// Whether the agent opened it in `window`.
    pub fn by_agent(&self, window: Address) -> bool {
        self.opened_in == Some(window)
    }

    /// Whether it is one of another window than the agent's, which is `window`, in the tree `frame`, and
    /// `stands` so. A context menu that the agent didn't open is the user's, wherever they are by now.
    /// Two windows that look the same can't be told apart in the tree: a menu bar's menu is the user's
    /// then when they are in another window of the application.
    pub fn of_another(&self, window: Address, frame: Option<&Node>, stands: Stands) -> bool {
        match (&self.window, frame, self.opened_in) {
            (Some(its), Some(frame), _) => its != frame,
            (_, _, Some(opened_in)) => opened_in != window,
            (Some(_), None, None) => stands == Stands::Beside,
            (None, _, None) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qt::Stands::{Behind, Beside, InFront};

    fn node(path: &str) -> Node {
        Node::new(":1.7", path).unwrap()
    }

    #[test]
    fn an_open_menu_is_told_from_what_else_is_shown() {
        let info = |role: &str, states: &[u32]| Info {
            node: node("/9"),
            role: role.into(),
            name: String::new(),
            states: States(states.iter().map(|bit| 1u64 << bit).sum()),
            extents: None,
            depth: 0,
        };
        let shows: &[u32] = &[States::VISIBLE, States::SHOWING];
        assert!(is_open(&info(POPUP, shows)));
        // One that was closed, and a list.
        assert!(!is_open(&info(POPUP, &[])));
        assert!(!is_open(&info(POPUP, &[States::SHOWING, States::DEFUNCT])));
        assert!(!is_open(&info("list", shows)));
    }

    #[test]
    fn an_application_that_is_busy_may_show_a_menu() {
        let nodes = [(node("/3"), 3), (node("/2"), 2), (node("/1"), 1)];
        let first = |open: fn(&Node) -> Result<bool, NoAnswer>| first_open(&nodes, open, || false);
        assert_eq!(first(|_| Ok(false)), Ok(None));
        let second = first(|node| Ok(node.path.as_str() != "/3"));
        assert_eq!(second, Ok(Some(&nodes[1])));
        // It isn't asked again once it didn't answer.
        let second_busy = |node: &Node| match node.path.as_str() {
            "/3" => Ok(false),
            "/2" => Err(NoAnswer),
            _ => panic!("asked"),
        };
        assert_eq!(first(second_busy), Err(NoAnswer));
        // Where it has shown none, it may still have a click to see to.
        let none: [(Node, ()); 0] = [];
        assert_eq!(first_open(&none, |_| Ok(true), || true), Ok(None));
        assert_eq!(first_open(&none, |_| Ok(true), || false), Err(NoAnswer));
    }

    #[test]
    fn a_menu_in_a_context_menu_says_no_window_either() {
        let role = |node: &Node| match node.path.as_str() {
            "/1" => Some("frame".to_owned()),
            "/5" => Some(POPUP.to_owned()),
            _ => None,
        };
        let lies = |top: Option<&str>| lies_in(top.map(node), role);
        // A menu bar's, and one in that.
        assert_eq!(lies(Some("/1")), (Some(node("/1")), None));
        // Popup menu, menu item, popup menu, application: what is found is the outermost menu.
        assert_eq!(lies(Some("/5")), (None, Some(node("/5"))));
        assert_eq!(lies(None), (None, None));
        // Something that doesn't answer isn't known to be a window.
        assert_eq!(lies(Some("/7")), (None, None));
    }

    #[test]
    fn a_menu_of_another_window_is_told_from_the_agents() {
        let (ours, theirs) = (node("/1"), node("/2"));
        let (here, there) = (Address(0x10), Address(0x20));
        let menu = |window: Option<&Node>, opened_in| Menu {
            node: node("/9"),
            window: window.cloned(),
            opened_in,
        };
        let another = |menu: Menu, frame, stands| menu.of_another(here, frame, stands);
        for stands in [InFront, Behind, Beside] {
            // A menu bar's menu says it. "p" would paste in the person's window.
            assert!(another(menu(Some(&theirs), None), Some(&ours), stands));
            assert!(!another(menu(Some(&ours), None), Some(&ours), stands));
            // A context menu is the agent's where it clicked or pressed something for it, and the
            // person's otherwise: also when they are on another workspace by now.
            assert!(!another(menu(None, Some(here)), Some(&ours), stands));
            assert!(another(menu(None, Some(there)), Some(&ours), stands));
            assert!(another(menu(None, None), Some(&ours), stands));
        }
        // One may hang over a window unless it is known to be another's.
        let over = |menu: Menu, frame| menu.may_be_over(here, frame);
        assert!(over(menu(Some(&ours), None), Some(&ours)) && over(menu(None, None), Some(&ours)));
        assert!(over(menu(Some(&theirs), None), None) && over(menu(None, Some(here)), None));
        assert!(!over(menu(Some(&theirs), None), Some(&ours)));
        assert!(!over(menu(None, Some(there)), Some(&ours)));
        // One of the window's own may be the person's all the same.
        assert!(menu(None, Some(here)).by_agent(here) && !menu(None, Some(there)).by_agent(here));
        assert!(!menu(Some(&ours), None).by_agent(here));
        // With two windows that look the same, which one is the agent's isn't known.
        assert!(!another(menu(Some(&ours), Some(here)), None, Beside));
        assert!(another(menu(Some(&ours), None), None, Beside));
        assert!(!another(menu(Some(&ours), None), None, Behind));
    }

    #[test]
    fn a_menu_is_the_agents_right_after_it_did_something_there() {
        let began = Instant::now();
        let ms = |ms: u64| began + Duration::from_millis(ms);
        let act = |window, pid, from, to: Option<u64>| Act {
            window: Address(window),
            pid,
            began: ms(from),
            ended: to.map(ms),
        };
        let acts = [
            act(0x10, 7, 1000, Some(1100)),
            act(0x20, 7, 5000, Some(5100)),
            act(0x30, 8, 5200, None),
        ];
        let opened = |pid, at| opened_in(&acts, pid, ms(at)).map(|w| w.0);
        assert_eq!(opened(7, 1050), Some(0x10));
        assert_eq!(opened(7, 1500), Some(0x10));
        // Before it did anything, or long after.
        assert_eq!(opened(7, 900), None);
        assert_eq!(opened(7, 3000), None);
        // The last one's; another application's says nothing. It may still go on.
        assert_eq!(opened(7, 5300), Some(0x20));
        assert_eq!(opened(8, 9000), Some(0x30));
        assert_eq!(opened(9, 5300), None);
    }
}
