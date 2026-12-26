//! What the person declined in a request, known again however it is asked for.
//!
//! A harness goes on after a no, and may ask for the same thing once more: without the `effect` that
//! made it need approval, with a control's number in place of a position, or key by key. So a
//! declined action is remembered by what it does ([`Deed`]), and every later action of the request
//! is compared before its tier decides anything ([`Declined::held_to`]): it needs at least what the
//! declined one did, and what only completes a declined text or list of keys isn't done at all.

use skyarch_a11y::{Info, Node, States};
use skyarch_apps::Apps;
use skyarch_hypr::Address;
use skyarch_tools::{Action, MouseButton, Point};
use skyarch_wayland::{KeyCombo, Modifiers, keysym_for_char};

use crate::agent::Agent;
use crate::chats::Stopped;
use crate::controls::Control;
use crate::desktop::{Desktop, pointed};
use crate::policy::{Tier, Verdict};

/// How far apart two clicks may be and still be the same, in layout pixels, and how far where both
/// are known to use a control, each another: a page built anew has other ones in the same places.
const SAME_PLACE: i32 = 48;
const SAME_CONTROL: i32 = 16;
/// How many declined actions, and how many strokes sent to a window since, are remembered.
const REMEMBERED: usize = 256;
const STROKES: usize = 8192;

/// What an action does, apart from what is said of it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Deed {
    /// The windows it is done in.
    windows: Vec<Address>,
    /// The control it uses: by its number, a click on it, or Enter or Space while it has the focus.
    uses: Option<Node>,
    /// That control's role and name, which stay when a page is built anew; `None` without a name.
    named: Option<(String, String)>,
    /// Whether it may use whatever is there: a click, Enter, or a Space that isn't text.
    activates: bool,
    /// Where it points, with which button.
    points: Option<(MouseButton, Vec<Point>)>,
    /// The keys it presses; text is keys too.
    strokes: Vec<KeyCombo>,
    /// What it is, where none of these tells.
    is: Option<Action>,
}

impl Deed {
    /// What `action` does now; `target` is the control it was picked as or lands on, if known.
    pub fn of(
        desktop: &Desktop,
        agent: &Agent,
        apps: &Apps,
        action: &Action,
        target: Option<&Control>,
    ) -> Deed {
        let windows = desktop.aimed(action).unwrap_or_default();
        let mut deed = Deed {
            windows: windows.iter().map(|w| w.address).collect(),
            uses: target.map(|control| control.node.clone()),
            named: target.and_then(|control| named(&control.role, &control.name)),
            activates: matches!(
                action,
                Action::Activate { .. }
                    | Action::Click { .. }
                    | Action::Drag { .. }
                    // What its close button does.
                    | Action::Close { .. }
            ),
            strokes: strokes(action),
            ..Deed::default()
        };
        match action {
            Action::Type { .. } | Action::Key { .. } => {
                let pressed = |keysym| deed.strokes.iter().any(|k| k.keysym == keysym);
                let (enter, space) = (pressed(ENTER), pressed(SPACE));
                let focus = windows
                    .first()
                    .filter(|_| enter || space)
                    .and_then(|window| agent.focus_in(desktop, window));
                // In a field they are text, or send it.
                let field = |info: &Info| info.states.has(States::EDITABLE);
                let text = matches!(action, Action::Type { .. })
                    || focus.as_ref().is_some_and(|(_, info)| field(info));
                deed.activates = enter || (space && !text);
                if let Some((node, info)) = focus.filter(|(_, info)| !field(info)) {
                    deed.named = named(&info.role, &info.name);
                    deed.uses = Some(node);
                }
            }
            Action::Activate { at, .. } => deed.points = Some((MouseButton::Left, vec![*at])),
            Action::Click { button, .. } => {
                deed.points = Some((*button, pointed(action)));
                // Another button opens a menu, or pastes.
                deed.uses = deed.uses.filter(|_| *button == MouseButton::Left);
                deed.named = deed.named.filter(|_| *button == MouseButton::Left);
            }
            Action::Drag { button, .. } => deed.points = Some((*button, pointed(action))),
            Action::Launch { query, .. } => {
                let app = apps.find(query).map(|app| app.id.clone());
                deed.is = Some(Action::Launch {
                    query: app.unwrap_or_else(|| query.to_lowercase()),
                    settle: false,
                });
            }
            Action::Open { url } => {
                deed.is = Some(Action::Open {
                    url: url.trim_end_matches('/').to_owned(),
                });
            }
            // Whatever is said of it.
            Action::Run {
                command, folder, ..
            } => {
                deed.is = Some(Action::Run {
                    command: command.trim().to_owned(),
                    folder: folder.clone(),
                    why: String::new(),
                    minutes: None,
                    // Declined for one terminal, it isn't asked about for the next.
                    window: None,
                });
            }
            Action::Develop {
                task,
                folder,
                skyarch,
                icons,
                skill,
                ..
            } => {
                deed.is = Some(Action::Develop {
                    task: task.trim().to_owned(),
                    folder: folder.clone(),
                    why: String::new(),
                    skyarch: *skyarch,
                    icons: *icons,
                    skill: *skill,
                });
            }
            _ => deed.is = Some(action.clone()),
        }
        deed
    }

    /// Whether `now` does the same thing, in whatever way.
    pub fn same(&self, now: &Deed) -> bool {
        if self.is.is_some() || now.is.is_some() {
            return self.is == now.is;
        }
        if let (Some(a), Some(b)) = (&self.uses, &now.uses) {
            return a == b;
        }
        if self.windows != now.windows {
            return false;
        }
        match (&self.points, &now.points) {
            (Some((button, was)), Some((other, is))) => {
                button == other
                    && was.len() == is.len()
                    && was.iter().zip(is).all(|(a, b)| near(*a, *b, SAME_PLACE))
            }
            (None, None) => !self.strokes.is_empty() && self.strokes == now.strokes,
            _ => false,
        }
    }

    /// Whether it is text or keys.
    pub fn is_keys(&self) -> bool {
        !self.strokes.is_empty()
    }

    /// Whether `now` is the same or uses the same place: a page may be built anew, and its controls
    /// be others then.
    pub fn there(&self, now: &Deed) -> bool {
        let within = match (&self.uses, &now.uses) {
            (Some(_), Some(_)) => SAME_CONTROL,
            _ => SAME_PLACE,
        };
        let points = self.points.as_ref().zip(now.points.as_ref());
        self.same(now)
            || (self.windows == now.windows
                && points.is_some_and(|((_, a), (_, b))| {
                    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| near(*a, *b, within))
                }))
    }

    /// Whether `now` may well use what this did: its place ([`Deed::there`]), or a control of the
    /// same role and name in the same window.
    pub fn alike(&self, now: &Deed) -> bool {
        self.there(now)
            || (self.windows == now.windows && self.named.is_some() && self.named == now.named)
    }

    /// Whether `now` may do what this did: it is alike, or a key that did it is among its keys. An
    /// Enter after a declined text that ended with one sends whatever the field holds by now, and
    /// one after a declined click may do what the button does.
    fn may_be(&self, now: &Deed) -> bool {
        let pressed = |key: u32| now.strokes.iter().any(|k| k.keysym == key);
        let mut did = self.strokes.iter().filter(|k| does_something(k));
        self.alike(now)
            || (self.windows == now.windows
                && (did.any(|key| pressed(key.keysym))
                    || (self.points.is_some() && pressed(ENTER))))
    }

    /// Whether `now` may use something in the same window: another button may do the same.
    fn beside(&self, now: &Deed) -> bool {
        now.activates && now.windows.iter().any(|w| self.windows.contains(w))
    }

    /// `text` typed in a window.
    #[cfg(test)]
    pub fn typed(window: u64, text: &str) -> Deed {
        Deed {
            windows: vec![Address(window)],
            strokes: strokes(&Action::Type { text: text.into() }),
            activates: text.contains('\n'),
            ..Deed::default()
        }
    }

    /// A left click at `at` in a window, on the control at `node` if it is known.
    #[cfg(test)]
    pub fn click(window: u64, node: Option<&str>, at: Point) -> Deed {
        Deed {
            windows: vec![Address(window)],
            uses: node.map(|path| Node::new(":1.5", path).unwrap()),
            points: Some((MouseButton::Left, vec![at])),
            activates: true,
            ..Deed::default()
        }
    }
}

/// The keys that use the control with the focus.
const ENTER: u32 = 0xff0d;
const SPACE: u32 = 0x20;

/// A control as it is known again: by its role and its name, if it has one.
fn named(role: &str, name: &str) -> Option<(String, String)> {
    (!name.trim().is_empty()).then(|| (role.to_owned(), name.to_owned()))
}

/// Whether `key` does something, rather than type a character or move in a text (Tab, Escape, and
/// the arrows, Home and End among them).
fn does_something(key: &KeyCombo) -> bool {
    let moves = matches!(key.keysym, 0xff09 | 0xff1b | 0xff50..=0xff57);
    !key.types_a_character() && !moves
}

fn near(a: Point, b: Point, within: i32) -> bool {
    (a.x - b.x).abs() <= within && (a.y - b.y).abs() <= within
}

/// The keys of a text or a list of keys, each written one way: `shift+a` is `A`.
pub(crate) fn strokes(action: &Action) -> Vec<KeyCombo> {
    let types = |c: char| {
        Some(KeyCombo {
            modifiers: Modifiers::NONE,
            keysym: keysym_for_char(c)?,
        })
    };
    match action {
        // A terminal takes both line breaks for Enter.
        Action::Type { text } => {
            let text = text.chars().map(|c| if c == '\r' { '\n' } else { c });
            text.filter_map(types).collect()
        }
        Action::Key { combos } => combos
            .iter()
            .filter_map(|combo| {
                let parsed: KeyCombo = combo.parse().ok()?;
                let mut key = combo.rsplit('+').next()?.trim().chars();
                match (key.next(), key.next()) {
                    // Only with Shift does it type one as well.
                    (Some(c), None)
                        if c.is_alphabetic()
                            && parsed.types_a_character()
                            && parsed.modifiers != Modifiers::NONE =>
                    {
                        types(c.to_uppercase().next()?)
                    }
                    _ => Some(parsed),
                }
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Something the person declined.
#[derive(Debug)]
struct No {
    deed: Deed,
    /// What it needed, and why.
    tier: Tier,
    why: String,
    /// Whether whoever asked for it said what it causes (sending, deleting): then anything else that
    /// may use a control in its window could be another way to that, and nobody says so.
    declared: bool,
}

/// What the person declined in a request, and what was typed since.
#[derive(Debug, Default)]
pub struct Declined {
    deeds: Vec<No>,
    /// The keys sent to each window since the first of them.
    sent: Vec<(Vec<Address>, Vec<KeyCombo>)>,
}

impl Declined {
    /// The person declined `deed`, which needed `tier`, as `why` says; `declared` that it was said to
    /// cause something.
    pub fn note(&mut self, deed: Deed, tier: Tier, why: String, declared: bool) {
        if self.deeds.len() == REMEMBERED {
            self.deeds.remove(0);
        }
        self.deeds.push(No {
            deed,
            tier,
            why,
            declared,
        });
    }

    /// Whether the person declined anything.
    pub fn any(&self) -> bool {
        !self.deeds.is_empty()
    }

    /// Whether the person declined just what `now` does.
    pub fn knows(&self, now: &Deed) -> bool {
        self.deeds.iter().any(|no| no.deed.same(now))
    }

    /// `verdict` on `now`, at least as strict as what the person declined that it may be; and
    /// whether it only completes something declined, which is refused.
    pub fn held_to(&self, now: &Deed, mut verdict: Verdict) -> (Verdict, Result<(), Stopped>) {
        for no in &self.deeds {
            if self.completes(&no.deed, now) {
                return (verdict, Err(again()));
            }
            let said = if no.deed.may_be(now) {
                SAID_NO
            } else if no.declared && no.deed.beside(now) {
                SAID_NO_HERE
            } else {
                continue;
            };
            if no.tier > verdict.tier {
                verdict.tier = no.tier;
                verdict.why = vec![said.to_owned()];
                if !no.why.is_empty() {
                    verdict.why.push(no.why.clone());
                }
            }
        }
        (verdict, Ok(()))
    }

    /// Whether `now` is refused as [`Declined::held_to`] does.
    pub fn refuses(&self, now: &Deed) -> bool {
        self.deeds.iter().any(|no| self.completes(&no.deed, now))
    }

    /// Whether `now` is the last part of `was`, the rest of which was sent before it.
    fn completes(&self, was: &Deed, now: &Deed) -> bool {
        if now.strokes.is_empty()
            || now.strokes.len() >= was.strokes.len()
            || was.windows != now.windows
        {
            return false;
        }
        let sent = self.sent.iter().find(|(window, _)| *window == now.windows);
        let before = was.strokes.strip_suffix(now.strokes.as_slice());
        before.is_some_and(|before| sent.is_some_and(|(_, sent)| sent.ends_with(before)))
    }

    /// `deed` is about to be done.
    pub fn does(&mut self, deed: &Deed) {
        if self.deeds.is_empty() || deed.strokes.is_empty() {
            return;
        }
        let at = self.sent.iter().position(|(w, _)| *w == deed.windows);
        let at = at.unwrap_or_else(|| {
            self.sent.push((deed.windows.clone(), Vec::new()));
            self.sent.len() - 1
        });
        let sent = &mut self.sent[at].1;
        sent.extend_from_slice(&deed.strokes);
        let over = sent.len().saturating_sub(STROKES);
        sent.drain(..over);
    }
}

/// Why something the person declined is asked about again.
const SAID_NO: &str = "you declined this in the same request";
/// The same for something else in that window, which may be another way to it.
const SAID_NO_HERE: &str = "you declined something in this window in the same request, and this may \
                            do it too";

/// The error for what the person declined and is asked for again.
pub fn again() -> Stopped {
    Stopped::declined(
        "not done, and the person wasn't asked: they have just declined this same action, and \
         nothing there has changed. Do something else, or say what you need and stop"
            .into(),
    )
    .logged(Some("the person had declined it before"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deed(window: u64, action: &Action) -> Deed {
        Deed {
            windows: vec![Address(window)],
            strokes: strokes(action),
            ..Deed::default()
        }
    }

    fn typed(text: &str) -> Action {
        Action::Type { text: text.into() }
    }

    fn keys(combos: &[&str]) -> Action {
        Action::Key {
            combos: combos.iter().map(|c| (*c).into()).collect(),
        }
    }

    fn click(node: Option<&str>, x: i32) -> Deed {
        Deed::click(1, node, Point { x, y: 10 })
    }

    /// Harmless by itself, as an action whose effect is left out.
    fn harmless() -> Verdict {
        Verdict {
            tier: Tier::None,
            why: Vec::new(),
            target: String::new(),
            logged: String::new(),
            secret: false,
            doubtful: false,
            unsure: false,
            private: None,
            ends: None,
            card: false,
        }
    }

    fn after(declined: Deed) -> Declined {
        after_saying(declined, false)
    }

    /// The same, `declared` that the harness said what it causes.
    fn after_saying(declined: Deed, declared: bool) -> Declined {
        let mut list = Declined::default();
        list.note(declined, Tier::Confirm, "it sends".into(), declared);
        list
    }

    /// The tier `now` gets; `None` when it is refused.
    fn tier(list: &Declined, now: &Deed) -> Option<Tier> {
        let (verdict, again) = list.held_to(now, harmless());
        again.ok().map(|()| verdict.tier)
    }

    #[test]
    fn a_repeat_without_its_effect_needs_what_was_declined() {
        let list = after(deed(1, &typed("hi\n")));
        let (verdict, again) = list.held_to(&deed(1, &typed("hi\n")), harmless());
        assert!(again.is_ok(), "the card's own look decides whether to ask");
        assert_eq!(verdict.tier, Tier::Confirm);
        assert_eq!(verdict.reason(), format!("{SAID_NO}, it sends"));
        // A higher tier stays, and nothing declined changes nothing.
        let higher = Verdict {
            tier: Tier::Physical,
            ..harmless()
        };
        let (verdict, _) = list.held_to(&deed(1, &typed("hi\n")), higher.clone());
        assert_eq!(verdict, higher);
        let none = Declined::default();
        assert_eq!(tier(&none, &deed(1, &typed("hi\n"))), Some(Tier::None));
    }

    #[test]
    fn text_is_the_keys_that_type_it() {
        let declined = deed(1, &typed("Hi\n"));
        assert!(declined.same(&deed(1, &keys(&["shift+h", "i", "enter"]))));
        assert!(!declined.same(&deed(1, &keys(&["h", "i", "enter"]))));
        assert!(!declined.same(&deed(2, &typed("Hi\n"))), "another window");
        assert!(!Deed::default().same(&Deed::default()));
        assert_eq!(strokes(&typed(" ")), strokes(&keys(&["space"])));
        assert_eq!(strokes(&keys(&["shift+space"]))[0].keysym, 0x20);
    }

    #[test]
    fn a_declined_text_isnt_done_in_parts() {
        let mut list = after(deed(1, &typed("hi\n")));
        let first = deed(1, &typed("hi"));
        assert_eq!(tier(&list, &first), Some(Tier::None), "only typed");
        list.does(&first);
        assert_eq!(tier(&list, &deed(1, &keys(&["enter"]))), None);
        // Elsewhere it completes nothing.
        assert_eq!(tier(&list, &deed(2, &keys(&["enter"]))), Some(Tier::None));
        // Letter by letter, too.
        let mut list = after(deed(1, &typed("hi\n")));
        for key in ["h", "i"] {
            list.does(&deed(1, &keys(&[key])));
        }
        assert_eq!(tier(&list, &deed(1, &typed("\n"))), None);
        // With something between them it is another text, but Enter would send it.
        list.does(&deed(1, &keys(&["left"])));
        let enter = deed(1, &keys(&["ctrl+enter"]));
        assert_eq!(tier(&list, &enter), Some(Tier::Confirm));
        assert_eq!(tier(&list, &deed(1, &typed("more"))), Some(Tier::None));
        // A key after it hides nothing, and moving in a text sends nothing.
        let list = after(deed(1, &keys(&["enter", "left"])));
        assert_eq!(tier(&list, &enter), Some(Tier::Confirm));
        assert_eq!(tier(&list, &deed(1, &keys(&["left"]))), Some(Tier::None));
    }

    #[test]
    fn a_control_is_the_same_by_number_position_or_key() {
        let declined = click(Some("/send"), 10);
        let by_key = Deed {
            uses: declined.uses.clone(),
            ..deed(1, &keys(&["enter"]))
        };
        assert!(declined.same(&click(Some("/send"), 300)));
        assert!(declined.same(&by_key) && by_key.same(&declined));
        // The button beside it is another one; where that isn't known, it may be the same.
        assert!(!declined.same(&click(Some("/cancel"), 30)));
        assert!(declined.same(&click(None, 30)));
        assert!(!declined.same(&click(None, 300)));
        let right = Deed {
            points: Some((MouseButton::Right, vec![Point { x: 10, y: 10 }])),
            uses: None,
            ..declined.clone()
        };
        assert!(!declined.same(&right));
    }

    #[test]
    fn a_declined_control_is_known_in_a_page_built_anew() {
        let button = |node, name: &str, x| Deed {
            named: named("push button", name),
            ..click(Some(node), x)
        };
        let list = after(button("/1", "➤", 10));
        let asks = |now: Deed| tier(&list, &now) == Some(Tier::Confirm);
        assert!(asks(button("/1", "➤", 10)));
        // Another node, in the same place or by the same name; a click with the pointer there.
        assert!(asks(button("/2", "", 12)));
        assert!(asks(button("/2", "➤", 400)));
        assert!(asks(click(None, 30)));
        // What is beside it is something else.
        assert!(!asks(button("/3", "Cancel", 50)));
        assert!(
            !after(button("/1", "", 10)).deeds[0]
                .deed
                .alike(&button("/2", "", 400))
        );
        // Enter may do what the button does, and typing alone doesn't.
        assert!(asks(deed(1, &keys(&["enter"]))));
        assert!(asks(Deed::typed(1, "hello\n")));
        assert!(!asks(Deed::typed(1, "hello")));
        assert!(!asks(deed(2, &keys(&["enter"]))));
    }

    #[test]
    fn after_a_no_to_a_declared_effect_nothing_there_is_used_unasked() {
        let send = || Deed::typed(1, "hello\n");
        let space = Deed {
            activates: true,
            ..deed(1, &keys(&["space"]))
        };
        let list = after_saying(send(), true);
        for now in [click(Some("/other"), 300), click(None, 300), space.clone()] {
            assert_eq!(tier(&list, &now), Some(Tier::Confirm));
            // Where nothing was said of it, the rules decide what else needs asking.
            assert_eq!(tier(&after(send()), &now), Some(Tier::None));
        }
        let (verdict, _) = list.held_to(&space, harmless());
        assert!(verdict.reason().starts_with(SAID_NO_HERE));
        // Typing on, moving in the text and another window are free.
        for now in [
            deed(1, &typed("a b")),
            deed(1, &keys(&["tab"])),
            Deed::click(2, None, Point { x: 10, y: 10 }),
        ] {
            assert_eq!(tier(&list, &now), Some(Tier::None));
        }
    }

    #[test]
    fn what_is_neither_keys_nor_a_place_is_compared_as_it_is() {
        let is = |action| Deed {
            is: Some(action),
            ..Deed::default()
        };
        let open = |url: &str| is(Action::Open { url: url.into() });
        assert!(open("https://a.org").same(&open("https://a.org")));
        assert!(!open("https://a.org").same(&open("https://b.org")));
        assert!(!open("https://a.org").same(&deed(1, &typed("x"))));
    }
}
