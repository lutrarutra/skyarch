//! A conversation with the agent, as data: its exchanges (a request and what came of it), the
//! workspace it belongs to, and the views watching it. The floating card and a pinned window can
//! show the same chat at once: each is a view of this, told of every change.

use std::cell::{Cell, Ref, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use gtk::glib;
use serde_json::Value;

use super::attach::Attached;
use super::messages::Act;
use crate::runs::{Id, Run};
use crate::usage::Warning;
use crate::watch::{Answering, Approval, Choice, When};

/// The most exchanges kept; older ones are dropped.
const KEPT: usize = 50;
/// The longest title, in characters, taken from the first request.
const TITLE_CHARS: usize = 28;

/// How far an exchange has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Asked here, not yet taken up.
    Waiting,
    Working,
    Done,
    Failed,
    /// Stopped by the person, with a no to an approval or by hand; or gone with the daemon.
    Declined,
    /// The agent goes on with it under a message that was written meanwhile, and that it has.
    Continued,
    /// A message that waited as the request it was for was stopped, or its agent went.
    Unsent,
}

/// A step the agent took, as shown: an icon, a style class and the words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub mark: &'static str,
    pub class: &'static str,
    pub text: String,
}

/// Why a request ended with its run of the daemon. The shell can't know for certain whether the
/// person stopped that, an update or a fault, so it doesn't say.
const GONE: &str = "the agent was no longer running";

impl Step {
    /// Whether it is the failure that ended the request with `error`, which has more words before it:
    /// the daemon tells what is left to put right as a step of its own, whole.
    fn says(&self, error: &str) -> bool {
        // Its first letter was made a capital.
        let mut text = self.text.chars();
        let first = text.next();
        self.class == "failed" && first.is_some() && error.ends_with(text.as_str())
    }

    /// The same, short enough for the progress sheet, which has no room for all of what failed.
    pub fn brief(&self) -> Step {
        Step {
            text: cut(&self.text, BRIEF_CHARS),
            ..self.clone()
        }
    }
}

/// One request and what came of it.
#[derive(Debug, Clone)]
pub struct Exchange {
    /// The chat's own number for it, which never changes.
    pub key: u64,
    /// The daemon's number for it, once known.
    pub id: Option<Id>,
    pub text: String,
    /// What the person sent with it.
    pub attached: Vec<Attached>,
    /// The skills that it calls by name.
    pub skills: Vec<String>,
    /// Who asked: `bus` (a chat), `cli`, …
    pub actor: String,
    /// When, as `HH:MM`.
    pub time: String,
    pub state: State,
    pub steps: Vec<Step>,
    /// The agent's own list of what is done and what is next, as it was last told.
    pub todo: Vec<Step>,
    pub answer: Option<String>,
    /// What there was to say of the agent's usage limits meanwhile.
    pub warnings: Vec<Step>,
    /// The action of it that waits for the person's approval.
    pub approval: Option<Approval>,
    /// It waits for the person's answers to its questions.
    pub asks: bool,
    /// How far what it waits for is, in words, where that takes long.
    pub progress: Option<String>,
    /// Who answers it.
    pub answering: Answering,
    /// Written while the agent was working, it waits for this, and the agent hasn't got it.
    pub waits: Option<When>,
    /// The person changes it now: what they have typed.
    pub editing: Option<String>,
    /// A run of the daemon went since it was asked, and it had no number: as a start is told before
    /// its run's end, none is to come once it is over.
    outlived: bool,
}

impl Exchange {
    /// Asked and not over: queued, or being worked on.
    pub fn is_running(&self) -> bool {
        matches!(self.state, State::Waiting | State::Working)
    }

    /// Whether the request `text` of `actor` may be this one, whose number isn't known. What is asked
    /// in a chat comes over the bus: the same words from a terminal are another's.
    fn is_unnumbered(&self, text: &str, actor: &str) -> bool {
        self.id.is_none()
            && self.state != State::Continued
            // One that is only what is attached has words of the daemon's.
            && (self.text == text || self.text.is_empty() && !self.attached.is_empty())
            && self.actor == actor
            && match self.state {
                State::Waiting => true,
                State::Declined => !self.outlived,
                _ => false,
            }
    }

    /// What it is about, in a line: its words, else what came with it.
    pub fn about(&self) -> &str {
        match (&*self.text, self.attached.first()) {
            ("", Some(attached)) => &attached.name,
            (text, _) => text,
        }
    }

    /// It ended without an error, as `why` says.
    fn decline(&mut self, why: &str) {
        self.state = State::Declined;
        self.approval = None;
        self.asks = false;
        self.progress = None;
        self.steps.push(Step {
            mark: "lucide-circle-small-symbolic",
            class: "muted",
            ..failure(&format!("stopped, as {why}"))
        });
    }

    /// What ended it before its goal was reached: its last step says so then.
    pub fn end(&self) -> Option<&Step> {
        let short = matches!(self.state, State::Failed | State::Declined);
        self.steps.last().filter(|_| short)
    }

    /// What it does now, in words, while it works.
    pub fn doing(&self) -> &str {
        self.progress.as_deref().unwrap_or("Working…")
    }
}

/// What changed, for the views.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Added(u64),
    Updated(u64),
    /// Only how far it is, in words: often, while something downloads.
    Progress(u64),
    /// The oldest went, to keep the chat short.
    Dropped(u64),
    Title,
    /// It was given another agent, model or effort, or follows the default again.
    Agent,
}

type Watcher = Rc<dyn Fn(&Change)>;
/// What is done with one of its messages, by its exchange's key.
type Acts = Box<dyn Fn(&Rc<Chat>, u64, Act)>;

pub struct Chat {
    /// The name the daemon knows it by: unique across shell runs, so the daemon never mixes a
    /// new chat with an old one's context.
    pub id: String,
    /// The workspace it belongs to, by name.
    pub workspace: String,
    /// The agent, model and effort chosen for it alone; `None` follows the default.
    choice: RefCell<Option<Choice>>,
    exchanges: RefCell<Vec<Exchange>>,
    next_key: Cell<u64>,
    watchers: RefCell<Vec<(u64, Watcher)>>,
    next_watcher: Cell<u64>,
    acts: RefCell<Option<Acts>>,
}

impl Chat {
    pub fn new(id: String, workspace: String) -> Rc<Chat> {
        Rc::new(Chat {
            id,
            workspace,
            choice: RefCell::default(),
            exchanges: RefCell::default(),
            next_key: Cell::new(1),
            watchers: RefCell::default(),
            next_watcher: Cell::new(1),
            acts: RefCell::default(),
        })
    }

    /// Its name in a tab or a window's title: the first request, shortened.
    pub fn title(&self) -> String {
        let exchanges = self.exchanges.borrow();
        let Some(first) = exchanges.first() else {
            return "New chat".to_owned();
        };
        let about = first.about();
        let mut title: String = about.chars().take(TITLE_CHARS).collect();
        if title.len() < about.len() {
            title = title.trim_end().to_owned() + "…";
        }
        title
    }

    /// What was chosen to answer in it alone; `None` when it follows the default.
    pub fn choice(&self) -> Option<Choice> {
        self.choice.borrow().clone()
    }

    /// Chooses what answers in it, or with `None` has it follow the default.
    pub fn set_choice(&self, choice: Option<Choice>) {
        if *self.choice.borrow() == choice {
            return;
        }
        *self.choice.borrow_mut() = choice;
        self.notify(Change::Agent);
    }

    pub fn exchanges(&self) -> Ref<'_, Vec<Exchange>> {
        self.exchanges.borrow()
    }

    pub fn is_empty(&self) -> bool {
        self.exchanges.borrow().is_empty()
    }

    /// Whether a request of it is asked and not over: queued, or being worked on.
    pub fn is_running(&self) -> bool {
        self.exchanges.borrow().iter().any(Exchange::is_running)
    }

    /// Calls `watcher` on every change until [`Chat::unwatch`] with the number returned.
    pub fn watch(&self, watcher: impl Fn(&Change) + 'static) -> u64 {
        let id = self.next_watcher.get();
        self.next_watcher.set(id + 1);
        self.watchers.borrow_mut().push((id, Rc::new(watcher)));
        id
    }

    pub fn unwatch(&self, id: u64) {
        self.watchers.borrow_mut().retain(|(each, _)| *each != id);
    }

    /// Whether the daemon's request `id` is one of this chat's.
    pub fn has(&self, id: Id) -> bool {
        self.exchanges.borrow().iter().any(|e| e.id == Some(id))
    }

    /// The exchange of the daemon's request `id`, as it is now.
    pub fn exchange(&self, id: Id) -> Option<Exchange> {
        let exchanges = self.exchanges.borrow();
        exchanges.iter().rev().find(|e| e.id == Some(id)).cloned()
    }

    /// Whether the request `text` of `actor` may be one asked here that has no number yet, in `state`:
    /// still waiting for it, or declined, as the daemon ended before it said it ([`Chat::lost`]),
    /// until that end is told too.
    pub fn waits_for(&self, text: &str, actor: &str, state: State) -> bool {
        self.exchanges
            .borrow()
            .iter()
            .any(|e| e.is_unnumbered(text, actor) && e.state == state)
    }

    /// A request typed in this chat, shown at once. Returns its key.
    #[cfg(test)]
    pub fn asked(&self, text: &str) -> u64 {
        self.asked_with(text, Vec::new(), "bus")
    }

    /// A request asked in this chat with what is `attached`, shown at once: typed (`bus`) or spoken (`voice`), as
    /// the daemon names it.
    pub fn asked_with(&self, text: &str, attached: Vec<Attached>, actor: &str) -> u64 {
        self.add_with(text, attached, actor, None, State::Waiting)
    }

    /// The exchange `key` calls these `skills` by name, and no others.
    pub fn calls(&self, key: u64, skills: &[String]) {
        self.update(
            |e| e.key == key && e.skills != skills,
            |e| e.skills = skills.to_vec(),
        );
    }

    /// Whether anything was sent in it that the daemon keeps.
    pub fn has_attached(&self) -> bool {
        let exchanges = self.exchanges.borrow();
        exchanges.iter().any(|e| !e.attached.is_empty())
    }

    /// The daemon queued the exchange `key` as request `id`.
    pub fn sent(&self, key: u64, id: Id) {
        self.update(|e| e.key == key, |e| e.id = Some(id));
    }

    /// The exchange `key` waits for the agent that works, which hasn't got it; or it is asked by itself.
    pub fn waits(&self, key: u64, waits: Option<When>) {
        let waiting = |e: &Exchange| e.key == key && e.state == State::Waiting;
        self.update(waiting, |e| e.waits = waits);
    }

    /// The agent of `request` has the `message`: it goes on under that.
    pub fn read(&self, message: Id, request: Id) {
        let Some(key) = self.exchange(message).map(|e| e.key) else {
            return;
        };
        let mut answering = None;
        self.update(
            |e| e.id == Some(request),
            |e| {
                answering = Some(e.answering.clone());
                e.state = State::Continued;
                e.id = None;
                (e.approval, e.asks, e.progress) = (None, false, None);
            },
        );
        self.update(
            |e| e.key == key,
            |e| {
                (e.waits, e.editing) = (None, None);
                e.id = Some(request);
                e.state = State::Working;
                e.answering = answering.unwrap_or_default();
            },
        );
    }

    /// The `message` won't be sent by itself any more.
    pub fn unsent(&self, message: Id) {
        self.update(
            |e| e.id == Some(message),
            |e| {
                (e.id, e.waits) = (None, None);
                e.state = State::Unsent;
            },
        );
    }

    /// The exchange `key`, as it is now.
    pub fn by_key(&self, key: u64) -> Option<Exchange> {
        self.exchanges
            .borrow()
            .iter()
            .find(|e| e.key == key)
            .cloned()
    }

    /// The person begins to change the message `key`.
    pub fn edit(&self, key: u64) {
        self.update(|e| e.key == key, |e| e.editing = Some(e.text.clone()));
    }

    /// They typed `text` so far. The view shows it already.
    pub fn draft(&self, key: u64, text: &str) {
        let editing = |e: &Exchange| e.key == key && e.editing.is_some();
        self.set(editing, |e| e.editing = Some(text.to_owned()));
    }

    /// They are done: it says `text` now, or what it did.
    pub fn edited(&self, key: u64, text: Option<&str>) {
        self.update(
            |e| e.key == key && e.editing.is_some(),
            |e| {
                e.editing = None;
                if let Some(text) = text {
                    text.clone_into(&mut e.text);
                }
            },
        );
    }

    pub fn is_editing(&self) -> bool {
        self.exchanges.borrow().iter().any(|e| e.editing.is_some())
    }

    /// Whether a message waits in it for its agent.
    pub fn has_waiting(&self) -> bool {
        self.exchanges.borrow().iter().any(|e| e.waits.is_some())
    }

    /// The person took the message `key` back.
    pub fn remove(&self, key: u64) {
        let at = self.exchanges.borrow().iter().position(|e| e.key == key);
        if let Some(at) = at {
            self.exchanges.borrow_mut().remove(at);
            self.notify(Change::Dropped(key));
        }
    }

    /// Calls `acts` with what the person does with one of its messages.
    pub fn connect_acts(&self, acts: impl Fn(&Rc<Chat>, u64, Act) + 'static) {
        self.acts.replace(Some(Box::new(acts)));
    }

    pub fn act(self: &Rc<Self>, key: u64, act: Act) {
        if let Some(acts) = &*self.acts.borrow() {
            acts(self, key, act);
        }
    }

    /// What the messages wait for is said anew: the agent waits for the person now, or no longer.
    fn renew_waiting(&self) {
        let waiting = |e: &&Exchange| e.waits.is_some() && e.editing.is_none();
        let keys: Vec<u64> = (self.exchanges.borrow().iter().filter(waiting))
            .map(|e| e.key)
            .collect();
        for key in keys {
            self.notify(Change::Updated(key));
        }
    }

    /// The exchange `key` couldn't be asked. Whether that is news: one that was taken up meanwhile
    /// ends as that request does.
    pub fn not_sent(&self, key: u64, error: &str) -> bool {
        let unsent = self.is_unsent(key);
        if unsent {
            self.update(
                |e| e.key == key,
                |e| {
                    e.state = State::Failed;
                    e.steps.push(failure(error));
                },
            );
        }
        unsent
    }

    /// The daemon ended before it said whether it took the exchange `key`: that ends as those it
    /// had do ([`Chat::gone`]), once.
    pub fn lost(&self, key: u64) {
        if self.is_unsent(key) {
            self.update(|e| e.key == key, |e| e.decline(GONE));
        }
    }

    fn is_unsent(&self, key: u64) -> bool {
        let exchanges = self.exchanges.borrow();
        let mut waiting = exchanges.iter().filter(|e| e.state == State::Waiting);
        waiting.any(|e| e.key == key && e.id.is_none())
    }

    /// The daemon took up request `id`: one of ours, or one asked elsewhere (a terminal) that
    /// this chat shows.
    pub fn started(&self, id: Id, text: &str, actor: &str) {
        // Ours, by number; or asked here and started before `AskIn`'s answer came back.
        let numbered = self.has(id);
        let ours = |e: &Exchange| match numbered {
            true => e.id == Some(id),
            false => e.is_unnumbered(text, actor),
        };
        let known = self.exchanges.borrow().iter().any(ours);
        if known {
            self.update(ours, |e| {
                e.id = Some(id);
                // Not one that ended with its daemon, which told of its start before that.
                if e.state == State::Waiting {
                    e.state = State::Working;
                    (e.waits, e.editing) = (None, None);
                }
            });
        } else {
            self.add(text, actor, Some(id), State::Working);
        }
    }

    /// A step of request `id`, as the daemon tells it.
    pub fn step(&self, id: Id, step: &Value) {
        self.update(
            |e| e.id == Some(id),
            |e| {
                if let Some(answer) = step["answer"].as_str() {
                    e.answer = Some(answer.to_owned());
                } else if let Some(list) = step["todo"].as_array() {
                    // All of it each time, in place of the one before.
                    e.todo = list.iter().filter_map(shown_entry).collect();
                } else if let Some(step) = shown_step(step) {
                    e.steps.push(step);
                }
            },
        );
    }

    /// The approvals `waiting` now, of any chat: each of its requests shows its own. Gives the
    /// requests whose approval came or went.
    pub fn show_approvals(&self, waiting: &[Approval]) -> Vec<Id> {
        let of = |id: Option<Id>| waiting.iter().find(|a| id.is_some() && a.request == id);
        let changed: Vec<Id> = self
            .exchanges
            .borrow()
            .iter()
            .filter(|e| e.approval.as_ref() != of(e.id))
            .filter_map(|e| e.id)
            .collect();
        for id in &changed {
            self.update(
                |e| e.id == Some(*id),
                |e| e.approval = of(Some(*id)).cloned(),
            );
        }
        if !changed.is_empty() {
            self.renew_waiting();
        }
        changed
    }

    /// The requests that wait for the person's answers now, of any chat. Gives those of this one where
    /// that changed.
    pub fn show_asks(&self, asking: &[Id]) -> Vec<Id> {
        let asks = |id: Id| asking.contains(&id);
        let changed: Vec<Id> = self
            .exchanges
            .borrow()
            .iter()
            .filter_map(|e| e.id.filter(|id| e.asks != asks(*id)))
            .collect();
        for id in &changed {
            self.update(|e| e.id == Some(*id), |e| e.asks = asks(*id));
        }
        if !changed.is_empty() {
            self.renew_waiting();
        }
        changed
    }

    /// How far the requests are that say so, of any chat, by number: each of this one's shows its
    /// own while it runs. Gives those where that changed.
    pub fn show_progress(&self, progress: &BTreeMap<Id, String>) -> Vec<Id> {
        let changed: Vec<Id> = self
            .exchanges
            .borrow()
            .iter()
            .filter(|e| e.is_running())
            .filter_map(|e| Some((e, e.id?)))
            .filter(|(e, id)| e.progress.as_ref() != progress.get(id))
            .map(|(_, id)| id)
            .collect();
        for id in &changed {
            let key = self.set(
                |e| e.id == Some(*id),
                |e| e.progress = progress.get(id).cloned(),
            );
            if let Some(key) = key {
                self.notify(Change::Progress(key));
            }
        }
        changed
    }

    /// Who answers the requests, of any chat, by number: each of this one's keeps its own from when
    /// it is taken up. Gives those where that changed.
    pub fn show_answering(&self, answering: &BTreeMap<Id, Answering>) -> Vec<Id> {
        let mut changed = Vec::new();
        for exchange in self.exchanges.borrow_mut().iter_mut() {
            let told = exchange.id.and_then(|id| Some((id, answering.get(&id)?)));
            if let Some((id, told)) = told
                && exchange.state == State::Working
                && exchange.answering != *told
            {
                exchange.answering = told.clone();
                changed.push(id);
            }
        }
        changed
    }

    /// The daemon's `run` is gone (None: whichever there was), and with it the requests it was given:
    /// they end here, and what was answered stays. Whether there were any.
    pub fn gone(&self, run: Option<Run>) -> bool {
        for exchange in self.exchanges.borrow_mut().iter_mut() {
            exchange.outlived |= exchange.id.is_none();
        }
        let waited: Vec<Id> = (self.exchanges.borrow().iter())
            .filter(|e| e.waits.is_some())
            .filter_map(|e| e.id)
            .filter(|id| run.is_none_or(|run| id.run == run))
            .collect();
        for id in waited {
            self.unsent(id);
        }
        let running: Vec<Id> = self
            .exchanges
            .borrow()
            .iter()
            .filter(|e| e.is_running())
            .filter_map(|e| e.id)
            .filter(|id| run.is_none_or(|run| id.run == run))
            .collect();
        for id in &running {
            self.declined(*id, GONE);
        }
        !running.is_empty()
    }

    /// Request `id` is done: `result` is the reply when `ok`, the error otherwise.
    pub fn finished(&self, id: Id, ok: bool, result: &str) {
        self.update(
            |e| e.id == Some(id),
            |e| {
                e.approval = None;
                e.asks = false;
                e.progress = None;
                if ok {
                    e.state = State::Done;
                } else {
                    e.state = State::Failed;
                    if !e.steps.last().is_some_and(|step| step.says(result)) {
                        e.steps.push(failure(result));
                    }
                }
            },
        );
    }

    /// Request `id` stopped as the person declined an action of it, or stopped it: `why` says
    /// which.
    pub fn declined(&self, id: Id, why: &str) {
        self.update(|e| e.id == Some(id), |e| e.decline(why));
    }

    /// Says, under the last exchange, that a usage limit is near or reached.
    pub fn warn(&self, warning: &Warning) {
        let step = Step {
            mark: "lucide-gauge-symbolic",
            class: if warning.reached {
                "limit-reached"
            } else {
                "muted"
            },
            text: warning.text.clone(),
        };
        self.update(|_| true, |e| e.warnings.push(step));
    }

    fn add(&self, text: &str, actor: &str, id: Option<Id>, state: State) -> u64 {
        self.add_with(text, Vec::new(), actor, id, state)
    }

    fn add_with(
        &self,
        text: &str,
        attached: Vec<Attached>,
        actor: &str,
        id: Option<Id>,
        state: State,
    ) -> u64 {
        let key = self.next_key.get();
        self.next_key.set(key + 1);
        let first = self.is_empty();
        let time = glib::DateTime::now_local()
            .ok()
            .and_then(|now| now.format("%H:%M").ok())
            .map(|t| t.to_string())
            .unwrap_or_default();
        let dropped = {
            let mut exchanges = self.exchanges.borrow_mut();
            exchanges.push(Exchange {
                key,
                id,
                text: text.to_owned(),
                attached,
                skills: Vec::new(),
                actor: actor.to_owned(),
                time,
                state,
                steps: Vec::new(),
                todo: Vec::new(),
                answer: None,
                warnings: Vec::new(),
                approval: None,
                asks: false,
                progress: None,
                answering: Answering::default(),
                waits: None,
                editing: None,
                outlived: false,
            });
            (exchanges.len() > KEPT).then(|| exchanges.remove(0).key)
        };
        if let Some(old) = dropped {
            self.notify(Change::Dropped(old));
        }
        self.notify(Change::Added(key));
        if first {
            self.notify(Change::Title);
        }
        key
    }

    fn update(&self, which: impl Fn(&Exchange) -> bool, change: impl FnOnce(&mut Exchange)) {
        if let Some(key) = self.set(which, change) {
            self.notify(Change::Updated(key));
        }
    }

    /// Changes the latest exchange that fits `which`, telling nobody; gives its key.
    fn set(
        &self,
        which: impl Fn(&Exchange) -> bool,
        change: impl FnOnce(&mut Exchange),
    ) -> Option<u64> {
        let mut exchanges = self.exchanges.borrow_mut();
        let exchange = exchanges.iter_mut().rev().find(|e| which(e))?;
        change(exchange);
        Some(exchange.key)
    }

    fn notify(&self, change: Change) {
        // Copied first: a watcher may watch or unwatch.
        let watchers: Vec<Watcher> = self
            .watchers
            .borrow()
            .iter()
            .map(|(_, w)| w.clone())
            .collect();
        for watcher in watchers {
            watcher(&change);
        }
    }
}

/// A step as shown, from the daemon's record of it; `None` for records that aren't steps.
fn shown_step(step: &Value) -> Option<Step> {
    let (mark, class, text) = if let Some(said) = step["said"].as_str() {
        ("lucide-check-symbolic", "done", said.to_owned())
    } else if let Some(why) = step["stopped"].as_str().filter(|_| step["failed"] == true) {
        // It leaves the person something to put right, and is whole for that.
        ("lucide-x-symbolic", "failed", capitalized(why))
    } else if let Some(why) = step["stopped"].as_str() {
        ("lucide-circle-small-symbolic", "muted", capitalized(why))
    } else if step["asked"] == "screenshot" {
        (
            "lucide-check-symbolic",
            "done",
            "Looked at the screen".to_owned(),
        )
    } else {
        return None;
    };
    Some(Step { mark, class, text })
}

/// An entry of the agent's list, as shown: a step's line, by how far it is.
fn shown_entry(entry: &Value) -> Option<Step> {
    let (mark, class) = match entry["state"].as_str()? {
        "done" => ("lucide-check-symbolic", "done"),
        "now" => ("lucide-circle-small-symbolic", "now"),
        _ => ("lucide-circle-small-symbolic", "muted"),
    };
    let text = entry["text"].as_str()?.to_owned();
    Some(Step { mark, class, text })
}

/// The most of an error shown, in characters: the daemon's can carry every step tried.
const FAILURE_CHARS: usize = 300;
/// The most of a step shown on the progress sheet, in characters: about three lines.
const BRIEF_CHARS: usize = 130;

fn failure(error: &str) -> Step {
    Step {
        mark: "lucide-x-symbolic",
        class: "failed",
        text: capitalized(&cut(error, FAILURE_CHARS)),
    }
}

/// The text's first `most` characters, with a sign that there are more.
fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => text[..end].trim_end().to_owned() + "…",
        None => text.to_owned(),
    }
}

pub fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_message_of_only_attachments_is_known_by_them() {
        let about = json!({ "kind": "text", "name": "notes.txt", "lines": 3 });
        let notes = Attached::read(7, &about, Vec::new(), Some("a".into()));
        let chat = Chat::new("chat".into(), "1".into());
        assert!(!chat.has_attached());
        chat.asked_with("", vec![notes], "bus");
        assert!(chat.has_attached());
        assert_eq!(chat.title(), "notes.txt");
        // The daemon tells it in words of its own.
        assert!(chat.waits_for("See what I attached.", "bus", State::Waiting));
        chat.asked("open it");
        assert!(!chat.waits_for("close it", "mcp", State::Waiting));
    }

    use crate::runs::{later, nth};

    fn approval(id: Id, request: Id) -> Approval {
        Approval {
            id,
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
        }
    }

    #[test]
    fn a_request_goes_from_asked_to_done_and_views_hear_of_it() {
        let chat = Chat::new("1-1".into(), "1".into());
        let heard = Rc::new(RefCell::new(Vec::new()));
        let log = heard.clone();
        chat.watch(move |change| log.borrow_mut().push(*change));
        assert_eq!(chat.title(), "New chat");
        let key = chat.asked("summarise some news from the BBC front page");
        assert_eq!(chat.title(), "summarise some news from the…");
        chat.sent(key, nth(7));
        chat.started(nth(7), "summarise some news from the BBC front page", "bus");
        assert!(chat.is_running());
        chat.step(nth(7), &json!({ "said": "Opened BBC News" }));
        // The agent's list takes the place of the one before, and is no step.
        for state in ["now", "done"] {
            let list =
                json!([{ "text": "Read it", "state": state }, { "text": "Tell", "state": "next" }]);
            chat.step(nth(7), &json!({ "todo": list }));
        }
        let todo: Vec<(String, &str)> = (chat.exchanges()[0].todo.iter())
            .map(|entry| (entry.text.clone(), entry.class))
            .collect();
        assert_eq!(
            todo,
            [("Read it".to_owned(), "done"), ("Tell".to_owned(), "muted")]
        );
        chat.step(nth(7), &json!({ "answer": "Two stories." }));
        chat.finished(nth(7), true, "{}");
        let exchange = chat.exchanges()[0].clone();
        assert_eq!(exchange.state, State::Done);
        assert!(!chat.is_running());
        assert_eq!(exchange.steps[0].text, "Opened BBC News");
        assert_eq!(exchange.answer.as_deref(), Some("Two stories."));
        assert_eq!(heard.borrow()[..2], [Change::Added(key), Change::Title]);
        assert!(chat.has(nth(7)));
    }

    #[test]
    fn a_start_before_the_number_came_back_is_still_ours() {
        let chat = Chat::new("1-1".into(), "1".into());
        let key = chat.asked("open firefox");
        chat.started(nth(3), "open firefox", "bus");
        chat.sent(key, nth(3));
        assert_eq!(chat.exchanges().len(), 1);
        assert_eq!(chat.exchanges()[0].state, State::Working);
        // One asked elsewhere is added.
        chat.started(nth(4), "open kitty", "cli");
        assert_eq!(chat.exchanges().len(), 2);
    }

    #[test]
    fn a_declined_request_stops_without_an_error() {
        let chat = Chat::new("1-1".into(), "1".into());
        chat.started(nth(3), "delete it", "bus");
        chat.declined(nth(3), "you declined: Press Enter on kitty");
        let exchange = chat.exchange(nth(3)).unwrap();
        assert_eq!(exchange.state, State::Declined);
        assert!(!chat.is_running());
        assert_eq!(exchange.steps[0].class, "muted");
        assert_eq!(
            exchange.steps[0].text,
            "Stopped, as you declined: Press Enter on kitty"
        );
    }

    /// Request 3 works, and the message 4 waits for its next step. The keys of both.
    fn steered() -> (Rc<Chat>, u64, u64) {
        let chat = Chat::new("1-1".into(), "1".into());
        let first = chat.asked("make a poster");
        chat.sent(first, nth(3));
        chat.started(nth(3), "make a poster", "bus");
        chat.step(nth(3), &json!({ "said": "Opened GIMP" }));
        let message = chat.asked("in blue");
        chat.sent(message, nth(4));
        chat.waits(message, Some(When::Step));
        (chat, first, message)
    }

    #[test]
    fn the_agent_goes_on_under_a_message_once_it_has_it() {
        let (chat, first, message) = steered();
        assert!(chat.has_waiting());
        chat.show_approvals(&[approval(nth(100), nth(3))]);
        assert!(chat.by_key(first).unwrap().approval.is_some());
        chat.show_approvals(&[]);
        chat.read(nth(4), nth(3));
        let (before, now) = (chat.by_key(first).unwrap(), chat.by_key(message).unwrap());
        assert_eq!((before.state, before.id), (State::Continued, None));
        assert_eq!(before.steps[0].text, "Opened GIMP");
        assert_eq!(
            (now.state, now.id, now.waits),
            (State::Working, Some(nth(3)), None)
        );
        // What comes after is the message's, and it ends there.
        chat.step(nth(3), &json!({ "answer": "It is blue." }));
        chat.show_approvals(&[approval(nth(101), nth(3))]);
        assert!(chat.by_key(message).unwrap().approval.is_some());
        chat.finished(nth(3), true, "{}");
        let now = chat.by_key(message).unwrap();
        assert_eq!(
            (now.state, now.answer.as_deref()),
            (State::Done, Some("It is blue."))
        );
        assert_eq!(chat.by_key(first).unwrap().answer, None);
        assert!(!chat.is_running());
        // The first asked again is another request.
        assert!(!chat.waits_for("make a poster", "bus", State::Continued));
    }

    #[test]
    fn two_messages_read_at_once_leave_the_agent_under_the_last() {
        let (chat, _, one) = steered();
        let two = chat.asked("and larger");
        chat.sent(two, nth(5));
        chat.waits(two, Some(When::Step));
        chat.read(nth(4), nth(3));
        chat.read(nth(5), nth(3));
        assert_eq!(chat.by_key(one).unwrap().state, State::Continued);
        assert_eq!(chat.by_key(two).unwrap().id, Some(nth(3)));
    }

    #[test]
    fn a_message_that_came_too_late_is_a_request_of_its_own() {
        let (chat, first, message) = steered();
        chat.finished(nth(3), true, "{}");
        chat.started(nth(4), "in blue", "bus");
        assert_eq!(chat.by_key(first).unwrap().state, State::Done);
        let now = chat.by_key(message).unwrap();
        assert_eq!(
            (now.state, now.id, now.waits),
            (State::Working, Some(nth(4)), None)
        );
        assert_eq!(chat.exchanges().len(), 2);
    }

    #[test]
    fn a_message_is_changed_or_taken_back_while_it_waits() {
        let (chat, _, message) = steered();
        chat.edit(message);
        chat.draft(message, "in gr");
        // An approval that comes meanwhile leaves what is typed alone.
        let heard = Rc::new(RefCell::new(Vec::new()));
        let log = heard.clone();
        chat.watch(move |change| log.borrow_mut().push(*change));
        chat.show_approvals(&[approval(nth(100), nth(3))]);
        assert!(!heard.borrow().contains(&Change::Updated(message)));
        assert_eq!(
            chat.by_key(message).unwrap().editing.as_deref(),
            Some("in gr")
        );
        chat.edited(message, Some("in green"));
        assert_eq!(chat.by_key(message).unwrap().text, "in green");
        // Not changed any more: it says at once that the person has to answer first.
        chat.show_approvals(&[]);
        assert!(heard.borrow().contains(&Change::Updated(message)));
        chat.edit(message);
        chat.edited(message, None);
        assert_eq!(chat.by_key(message).unwrap().text, "in green");
        chat.remove(message);
        assert!(!chat.has_waiting() && chat.exchanges().len() == 1);
    }

    #[test]
    fn what_waits_isnt_sent_after_a_stop_or_the_daemons_end() {
        let (chat, _, message) = steered();
        // What is being typed stays.
        chat.edit(message);
        chat.unsent(nth(4));
        chat.declined(nth(3), "you asked it to stop");
        let now = chat.by_key(message).unwrap();
        assert_eq!((now.state, now.id, now.waits), (State::Unsent, None, None));
        assert!(now.editing.is_some() && !chat.is_running());
        let (chat, first, message) = steered();
        assert!(chat.gone(Some(nth(1).run)));
        assert_eq!(chat.by_key(first).unwrap().state, State::Declined);
        assert_eq!(chat.by_key(message).unwrap().state, State::Unsent);
    }

    #[test]
    fn a_warning_goes_under_the_last_exchange() {
        let chat = Chat::new("1-1".into(), "1".into());
        chat.asked("open firefox");
        let last = chat.asked("open kitty");
        chat.warn(&Warning {
            text: "The limit is used up.".into(),
            reached: true,
        });
        let exchanges = chat.exchanges();
        assert!(exchanges[0].warnings.is_empty());
        assert_eq!(exchanges[1].key, last);
        assert_eq!(exchanges[1].warnings[0].class, "limit-reached");
        assert!(exchanges[1].steps.is_empty());
    }

    #[test]
    fn a_stopped_request_says_so() {
        let chat = Chat::new("1-1".into(), "1".into());
        chat.started(nth(3), "delete it", "bus");
        chat.declined(nth(3), "you asked it to stop");
        assert_eq!(
            chat.exchange(nth(3)).unwrap().steps[0].text,
            "Stopped, as you asked it to stop"
        );
    }

    #[test]
    fn a_request_keeps_who_answers_it() {
        let chat = Chat::new("1-1".into(), "1".into());
        let by = |agent: &str, runs_on: Option<&str>| Answering {
            agent: agent.into(),
            model: None,
            effort: None,
            runs_on: runs_on.map(str::to_owned),
        };
        chat.started(nth(3), "open firefox", "bus");
        let told = BTreeMap::from([(nth(3), by("codex", None)), (nth(4), by("skyarch", None))]);
        assert_eq!(chat.show_answering(&told), [nth(3)]);
        assert!(chat.show_answering(&told).is_empty());
        // Another agent picked for the chat is the next request's.
        chat.set_choice(Some(Choice {
            agent: "skyarch".into(),
            ..Choice::default()
        }));
        assert_eq!(chat.exchange(nth(3)).unwrap().answering, by("codex", None));
        let told = BTreeMap::from([(nth(3), by("codex", Some("gpt-6-luna")))]);
        assert_eq!(chat.show_answering(&told), [nth(3)]);
        chat.finished(nth(3), true, "{}");
        // Over: a daemon that started again counts from 1 too.
        assert!(
            chat.show_answering(&BTreeMap::from([(nth(3), by("skyarch", None))]))
                .is_empty()
        );
        assert_eq!(chat.exchange(nth(3)).unwrap().answering.agent, "codex");
    }

    #[test]
    fn what_is_left_to_put_right_stays_whole_when_a_stop_came_too_late() {
        let chat = Chat::new("1-1".into(), "1".into());
        chat.started(nth(3), "update the system", "bus");
        let why = format!("The system is upgraded, but {}", "x".repeat(500));
        chat.step(nth(3), &json!({ "stopped": why, "failed": true }));
        chat.declined(nth(3), "you asked it to stop");
        let steps = chat.exchange(nth(3)).unwrap().steps;
        assert_eq!((steps[0].class, &steps[0].text), ("failed", &why));
        assert_eq!(steps[1].text, "Stopped, as you asked it to stop");
    }

    #[test]
    fn what_is_left_to_put_right_is_shown_once() {
        let why = format!("the system is upgraded, but {}", "x".repeat(500));
        let ended = |result: &str| {
            let chat = Chat::new("1-1".into(), "1".into());
            chat.started(nth(3), "update the system", "bus");
            chat.step(nth(3), &json!({ "stopped": why, "failed": true }));
            chat.finished(nth(3), false, result);
            let exchange = chat.exchange(nth(3)).unwrap();
            assert_eq!(exchange.state, State::Failed);
            exchange.steps
        };
        let steps = ended(&format!("upgrade failed after 0 steps: {why}"));
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].text, capitalized(&why));
        // Another error is told beside it.
        assert_eq!(ended("no model")[1].text, "No model");
        // The progress sheet has little room; the chat keeps it whole.
        let brief = steps[0].brief();
        assert_eq!((brief.class, brief.mark), (steps[0].class, steps[0].mark));
        assert_eq!(brief.text.chars().count(), BRIEF_CHARS + 1);
        assert!(brief.text.starts_with("The system is upgraded, but x"));
        let short = ended("no model")[1].clone();
        assert_eq!(short.brief(), short);
    }

    #[test]
    fn a_running_request_says_how_far_it_is() {
        let chat = Chat::new("1-1".into(), "1".into());
        chat.started(nth(3), "install gimp", "bus");
        assert_eq!(chat.exchange(nth(3)).unwrap().doing(), "Working…");
        let at = |text: &str| {
            BTreeMap::from([(nth(3), text.to_owned()), (nth(9), "another's".to_owned())])
        };
        assert_eq!(chat.show_progress(&at("Installing GIMP: 40%")), [nth(3)]);
        assert_eq!(
            chat.exchange(nth(3)).unwrap().doing(),
            "Installing GIMP: 40%"
        );
        assert!(chat.show_progress(&at("Installing GIMP: 40%")).is_empty());
        // Over, whatever is told late.
        chat.finished(nth(3), true, "");
        assert_eq!(chat.exchange(nth(3)).unwrap().progress, None);
        assert!(chat.show_progress(&at("Installing GIMP: 41%")).is_empty());
    }

    #[test]
    fn each_request_shows_its_own_approval() {
        let chat = Chat::new("1-1".into(), "1".into());
        chat.started(nth(3), "delete it", "bus");
        chat.started(nth(4), "write a mail", "bus");
        // Another chat's isn't shown here.
        let waiting = [approval(nth(100), nth(4)), approval(nth(101), nth(9))];
        assert_eq!(chat.show_approvals(&waiting), [nth(4)]);
        assert_eq!(
            chat.exchange(nth(4)).unwrap().approval.unwrap().id,
            nth(100)
        );
        assert!(chat.exchange(nth(3)).unwrap().approval.is_none());
        assert!(chat.show_approvals(&waiting).is_empty(), "nothing new");
        // The next one of the same request is another.
        assert_eq!(chat.show_approvals(&[approval(nth(102), nth(4))]), [nth(4)]);
        assert_eq!(
            chat.exchange(nth(4)).unwrap().approval.unwrap().id,
            nth(102)
        );
        assert_eq!(chat.show_approvals(&[]), [nth(4)]);
    }

    #[test]
    fn running_requests_end_with_their_run_of_the_daemon() {
        let chat = Chat::new("1-1".into(), "1".into());
        let run = Some(nth(1).run);
        chat.started(nth(3), "what is 2 plus 3", "bus");
        chat.step(nth(3), &json!({ "answer": "5" }));
        chat.finished(nth(3), true, "{}");
        assert!(!chat.gone(run), "over already");
        chat.started(nth(4), "write a mail", "bus");
        assert!(!chat.gone(Some(later(1).run)), "another's end");
        assert!(chat.gone(run));
        assert!(!chat.is_running());
        let ended = chat.exchange(nth(4)).unwrap();
        assert_eq!(ended.state, State::Declined);
        assert_eq!(
            ended.steps[0].text,
            "Stopped, as the agent was no longer running"
        );
        let kept = chat.exchange(nth(3)).unwrap();
        assert_eq!(
            (kept.state, kept.answer.as_deref()),
            (State::Done, Some("5"))
        );
        // The bus went, and with it whichever run there was.
        chat.started(later(4), "write a mail", "bus");
        assert!(chat.gone(None));
    }

    #[test]
    fn the_daemons_end_is_said_once_while_a_request_is_sent() {
        let run = nth(1).run;
        let says = |chat: &Chat| -> Vec<(State, Vec<String>)> {
            let words = |e: &Exchange| e.steps.iter().map(|s| s.text.clone()).collect();
            let exchanges = chat.exchanges();
            exchanges.iter().map(|e| (e.state, words(e))).collect()
        };
        let start = |chat: &Chat, _| chat.started(nth(3), "write a mail", "bus");
        let gone = |chat: &Chat, _| {
            chat.gone(Some(run));
        };
        let lost = |chat: &Chat, key| chat.lost(key);
        let fails = |chat: &Chat, key| {
            chat.not_sent(key, "no answer");
        };
        type Told<'a> = &'a dyn Fn(&Chat, u64);
        // The start and the end come in this order, the question's own outcome at any time.
        let orders: [[Told; 3]; 4] = [
            [&start, &gone, &lost],
            [&start, &lost, &gone],
            [&lost, &start, &gone],
            [&start, &fails, &gone],
        ];
        let once = vec!["Stopped, as the agent was no longer running".to_owned()];
        for (n, order) in orders.iter().enumerate() {
            let chat = Chat::new("1-1".into(), "1".into());
            let key = chat.asked("write a mail");
            for told in order {
                told(&chat, key);
            }
            assert_eq!(says(&chat), [(State::Declined, once.clone())], "order {n}");
        }
        // It never came to a start.
        let chat = Chat::new("1-1".into(), "1".into());
        let key = chat.asked("write a mail");
        gone(&chat, key);
        lost(&chat, key);
        assert_eq!(says(&chat), [(State::Declined, once)]);
        // Nobody was there to ask: an error.
        let key = chat.asked("write a mail");
        assert!(chat.not_sent(key, "the agent isn't running"));
        assert_eq!(says(&chat)[1].0, State::Failed);
    }

    #[test]
    fn a_lost_question_isnt_another_programs_with_the_same_words() {
        type Told<'a> = &'a dyn Fn(&Chat, u64);
        let gone = |chat: &Chat, _| {
            chat.gone(Some(nth(1).run));
        };
        let lost = |chat: &Chat, key| chat.lost(key);
        let orders: [[Told; 2]; 2] = [[&lost, &gone], [&gone, &lost]];
        for order in orders {
            let chat = Chat::new("1-1".into(), "1".into());
            let key = chat.asked("write a mail");
            for told in order {
                told(&chat, key);
            }
            assert!(!chat.waits_for("write a mail", "bus", State::Declined));
            chat.started(later(1), "write a mail", "bus");
            let exchanges = chat.exchanges();
            let each: Vec<_> = exchanges.iter().map(|e| (e.id, e.state)).collect();
            let new = (Some(later(1)), State::Working);
            assert_eq!(each, [(None, State::Declined), new]);
        }
        // One that waits is the next run's when that takes it up.
        let chat = Chat::new("1-1".into(), "1".into());
        chat.asked("write a mail");
        gone(&chat, 0);
        chat.started(later(1), "write a mail", "bus");
        assert_eq!(chat.exchanges().len(), 1);
        assert_eq!(chat.exchanges()[0].state, State::Working);
    }

    #[test]
    fn the_same_words_from_a_terminal_dont_take_a_chats_place() {
        let chat = Chat::new("1-1".into(), "1".into());
        let first = chat.asked("open firefox");
        chat.started(nth(3), "open firefox", "cli");
        chat.started(nth(4), "open firefox", "bus");
        let ids = |chat: &Chat| -> Vec<_> { chat.exchanges().iter().map(|e| e.id).collect() };
        assert_eq!(ids(&chat), [Some(nth(4)), Some(nth(3))]);
        chat.sent(first, nth(4));
        // Asked twice, and the first is started before the second has its number.
        let twice = [chat.asked("again"), chat.asked("again")];
        chat.sent(twice[0], nth(5));
        chat.started(nth(5), "again", "bus");
        assert_eq!(ids(&chat)[2..], [Some(nth(5)), None]);
    }

    #[test]
    fn what_a_later_run_tells_is_not_shown_by_an_earlier_ones_request() {
        let chat = Chat::new("1-1".into(), "1".into());
        chat.started(nth(3), "write a mail", "bus");
        let far = |id| BTreeMap::from([(id, "Installing GIMP: 40%".to_owned())]);
        assert!(chat.show_progress(&far(later(3))).is_empty());
        let who = |id| {
            let codex = Answering {
                agent: "codex".into(),
                ..Answering::default()
            };
            BTreeMap::from([(id, codex)])
        };
        assert!(chat.show_answering(&who(later(3))).is_empty());
        assert!(
            chat.show_approvals(&[approval(later(9), later(3))])
                .is_empty()
        );
        assert_eq!(chat.show_progress(&far(nth(3))), [nth(3)]);
        assert_eq!(chat.show_answering(&who(nth(3))), [nth(3)]);
        assert_eq!(chat.show_approvals(&[approval(nth(9), nth(3))]), [nth(3)]);
    }

    #[test]
    fn a_long_error_is_shown_shortened() {
        assert_eq!(failure("no model").text, "No model");
        let long = "x".repeat(1000);
        let shown = failure(&long).text;
        assert_eq!(shown.chars().count(), FAILURE_CHARS + 1);
        assert!(shown.ends_with('…'));
    }
}
