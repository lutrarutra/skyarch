//! The chats: the requests in words that run now, and those that ended a short while ago.
//!
//! Several chats may run on one workspace. Each one is told about the others there (the `chats`
//! context provider), so it leaves their windows alone and knows what they do; the shell reads
//! the same list from the bus (`Chats`).

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use skyarch_hypr::Address;
use skyarch_tools::Action;

use crate::attachments::Attachments;
use crate::messages::Messages;
use crate::secrets::Secrets;

/// How long a chat that ended is still listed.
const KEEP: Duration = Duration::from_secs(600);
/// The most chats listed; the oldest that ended go first.
const MAX_CHATS: usize = 16;
/// The longest answer kept, in characters.
const MAX_ANSWER: usize = 160;

/// What a chat is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Waiting for the desktop, which another chat holds.
    Waiting,
    /// Waiting for the model.
    Thinking,
    /// Looking at the desktop, or acting on it.
    Acting,
    /// Waiting for the person: to approve an action, or to answer a question.
    Asking,
    /// Ended, its goal reached or answered.
    Done,
    /// Ended short of its goal.
    Failed,
    /// Ended by the person's own no to an approval.
    Declined,
    /// Ended as the person stopped it.
    Stopped,
}

impl State {
    pub fn running(self) -> bool {
        !matches!(
            self,
            State::Done | State::Failed | State::Declined | State::Stopped
        )
    }

    /// In words, for the model.
    fn said(self) -> &'static str {
        match self {
            State::Waiting => "waiting for its turn",
            State::Thinking => "thinking",
            State::Acting => "acting",
            State::Asking => "waiting for the user",
            State::Done => "done",
            State::Failed => "stopped",
            State::Declined => "declined by the user",
            State::Stopped => "stopped by the user",
        }
    }
}

/// Why a request, or an action of it, ended short of its goal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stopped {
    /// `Failed`, `Declined` or `Stopped`.
    pub state: State,
    /// In words.
    pub why: String,
    /// An action wasn't done as things aren't as they were when it was chosen: the model is told
    /// why and looks again.
    pub changed: bool,
    /// What the audit log says of it. Words of the program's own: `why` may repeat a window's
    /// title, a command or what was typed, and those are never recorded.
    pub logged: Option<&'static str>,
}

impl Stopped {
    /// The person's no to an approval.
    pub fn declined(why: String) -> Stopped {
        Stopped {
            state: State::Declined,
            why,
            changed: false,
            logged: Some("the person declined it"),
        }
    }

    /// The person stopped the request.
    pub fn by_person() -> Stopped {
        Stopped {
            state: State::Stopped,
            why: "you asked it to stop".into(),
            changed: false,
            logged: Some("the person stopped it"),
        }
    }

    /// Refuses to go on with a request the person is stopping, or a call its harness gave up
    /// waiting for; `begun` says that part of it was done, for the audit log.
    pub fn over(stopping: bool, gave_up: bool, begun: bool) -> Result<(), Stopped> {
        let stopped = match (stopping, gave_up) {
            (true, _) => Stopped::by_person(),
            (false, true) => "not done: the agent no longer waits for it".into(),
            (false, false) => return Ok(()),
        };
        Err(match (begun, stopping) {
            (false, _) => stopped,
            (true, true) => stopped.logged(Some("the person stopped it partway")),
            (true, false) => "done in part: the agent no longer waits for it".into(),
        })
    }

    /// What ended it, where the person is `stopping` the request: a wait that they cut short says that nothing came.
    pub fn or_by_person(self, stopping: bool) -> Stopped {
        match stopping && self.state == State::Failed {
            true => Stopped::by_person().logged(Some("the person stopped it partway")),
            false => self,
        }
    }

    /// Not done, as `why` changed, `logged` for the audit log: the model may look again.
    pub fn changed(logged: &'static str, why: String) -> Stopped {
        Stopped {
            changed: true,
            logged: Some(logged),
            ..why.into()
        }
    }

    /// The same, with the words the audit log may have for it.
    pub fn logged(self, logged: Option<&'static str>) -> Stopped {
        Stopped { logged, ..self }
    }
}

/// An error, unless said otherwise.
impl From<String> for Stopped {
    fn from(why: String) -> Stopped {
        Stopped {
            state: State::Failed,
            why,
            changed: false,
            logged: None,
        }
    }
}

/// Words written in the program hold nothing that was typed: the audit log may have them.
impl From<&'static str> for Stopped {
    fn from(why: &'static str) -> Stopped {
        Stopped::from(why.to_owned()).logged(Some(why))
    }
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl std::error::Error for Stopped {}

/// The desktop's error: its words, or the stop it met on the way.
impl From<crate::desktop::Error> for Stopped {
    fn from(e: crate::desktop::Error) -> Stopped {
        match e.downcast::<Stopped>() {
            Ok(stopped) => *stopped,
            Err(e) => e.to_string().into(),
        }
    }
}

/// The words alone, for a harness's tool call: the harness goes on from there.
impl From<Stopped> for String {
    fn from(stopped: Stopped) -> String {
        stopped.why
    }
}

/// One chat's request.
#[derive(Debug, Clone, Serialize)]
pub struct Chat {
    /// The request's number, as `Started` and `Finished` on the bus give it.
    pub request: u32,
    /// The conversation's name in the shell, if it was asked in one.
    pub chat: Option<String>,
    /// The workspace it was asked on: its name, and its ID (not shown).
    pub workspace: String,
    #[serde(skip)]
    pub workspace_id: i64,
    pub state: State,
    /// The request, in the user's words.
    pub goal: String,
    /// The agent that answers it, by its ID (`claude-code`), once that is settled.
    pub agent: Option<&'static str>,
    /// The model chosen for it, as the agent list names it; None: the agent's own default.
    pub model: Option<String>,
    /// The effort it is asked with (`high`); None: the model's own.
    pub effort: Option<String>,
    /// The model it does run on, in the words of whoever runs it (`claude-opus-5-5`), once known.
    pub runs_on: Option<String>,
    /// The windows it holds (their class), which other chats leave alone.
    pub windows: Vec<String>,
    /// The window it works in, by its address, once it did something there.
    pub window: Option<Address>,
    /// The number of the workspace it works on, as it was then: that window may have been moved since, or closed.
    /// None on one without a number, or before it is known.
    pub works_on: Option<i64>,
    /// How far what it waits for is, in words, where that takes long: `Installing GIMP: 40%`.
    pub progress: Option<String>,
    /// Its answer, or why it stopped, once it ended.
    pub answer: Option<String>,
    #[serde(skip)]
    changed: Option<Instant>,
    /// The person asked it to stop.
    #[serde(skip)]
    stop: bool,
    /// What it does goes on by itself, or waits for the person ([`Chats::aside`]).
    #[serde(skip)]
    aside: bool,
}

impl Chat {
    /// The chat in a line for the model.
    pub fn line(&self) -> String {
        let mut line = format!("{:?}: {}", self.goal, self.state.said());
        if !self.windows.is_empty() {
            line += &format!(", in {}", self.windows.join(", "));
        }
        if let Some(answer) = &self.answer {
            line += &format!(" ({answer})");
        }
        line
    }
}

/// How far a request is that was asked to stop and hasn't ended yet, for the person.
const STOPPING: &str = "Stopping…";

/// Something to tell of each change: the list as JSON.
pub type Tell = Box<dyn Fn(&str) + Send>;

/// See the module's documentation.
#[derive(Default)]
pub struct Chats {
    list: Mutex<Vec<Chat>>,
    tell: Mutex<Option<Tell>>,
    /// What each request that runs put into password fields.
    secrets: Mutex<HashMap<u32, Secrets>>,
    /// The requests that run whose answers are read aloud.
    aloud: Mutex<HashSet<u32>>,
    /// The skills that each request that runs calls by name, by their IDs.
    called: Mutex<HashMap<u32, Vec<String>>>,
    /// The requests given a number that haven't begun yet, and whether the person stopped them already.
    /// Locked with `list` held, so that a stop finds a request here or there.
    queued: Mutex<HashMap<u32, bool>>,
    /// What the person wrote in chats whose agent is still working.
    pub messages: Messages,
    /// What they attached to messages.
    pub attachments: Attachments,
}

impl std::fmt::Debug for Chats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chats")
            .field("list", &self.snapshot())
            .finish_non_exhaustive()
    }
}

impl Chats {
    /// Has each change told, as the whole list.
    pub fn tell(&self, tell: Tell) {
        *self.tell.lock().unwrap_or_else(|e| e.into_inner()) = Some(tell);
    }

    /// Request `request` is to begin: whoever asked for it is told its number, and may stop it from
    /// then on.
    pub fn queue(&self, request: u32) {
        self.queued().insert(request, false);
    }

    /// Request `request` won't begin after all.
    pub fn drop_queued(&self, request: u32) {
        self.queued().remove(&request);
        self.called().remove(&request);
    }

    fn queued(&self) -> MutexGuard<'_, HashMap<u32, bool>> {
        self.queued.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Request `request` starts, asked on `workspace` (ID, name), in the conversation `chat`.
    pub fn begin(&self, request: u32, chat: Option<&str>, workspace: (i64, &str), goal: &str) {
        self.change(|list| {
            let stop = self.queued().remove(&request).unwrap_or(false);
            list.retain(|c| c.request != request);
            list.push(Chat {
                request,
                chat: chat.map(str::to_owned),
                workspace: workspace.1.to_owned(),
                workspace_id: workspace.0,
                state: State::Waiting,
                goal: goal.to_owned(),
                agent: None,
                model: None,
                effort: None,
                runs_on: None,
                windows: Vec::new(),
                window: None,
                works_on: None,
                progress: None,
                answer: None,
                changed: Some(Instant::now()),
                stop,
                aside: false,
            });
        });
    }

    /// Has request `request` stop; false when it isn't running, nor about to. It ends once it notices
    /// ([`Chats::stopping`]), and only then does its state change; until then it says that it was heard.
    pub fn stop(&self, request: u32) -> bool {
        {
            // Before anything else: whoever is told may take a moment.
            let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
            let chat = list
                .iter_mut()
                .find(|c| c.request == request && c.state.running());
            match chat {
                Some(chat) => chat.stop = true,
                None => match self.queued().get_mut(&request) {
                    Some(stop) => *stop = true,
                    None => return false,
                },
            }
        }
        self.update(request, |chat| {
            let runs = chat.state.running();
            if runs {
                chat.progress = Some(STOPPING.into());
            }
            runs
        });
        true
    }

    /// Whether the person asked request `request` to stop.
    pub fn stopping(&self, request: u32) -> bool {
        let list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        list.iter().any(|c| c.request == request && c.stop)
    }

    /// Whether some request is really at work, not waiting for its turn or for the person.
    pub fn working(&self) -> bool {
        works(&self.list.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Does `f`, a job of another program's that request `request` only waits for. It doesn't count as
    /// work ([`Chats::working`]): the job may wait for the person's password, or hang, and the computer
    /// would never lock. It goes on behind the lock screen.
    pub fn aside<R>(&self, request: Option<u32>, f: impl FnOnce() -> R) -> R {
        let set = |aside| {
            if let Some(request) = request {
                self.update(request, |chat| {
                    chat.aside = aside;
                    false
                });
            }
        };
        set(true);
        let outcome = f();
        set(false);
        outcome
    }

    /// What request `request` does now.
    pub fn state(&self, request: u32, state: State) {
        self.update(request, |chat| {
            if chat.state == state {
                return false;
            }
            chat.state = state;
            true
        });
    }

    /// Who answers request `request`: the agent, and the model and effort chosen, if they were.
    pub fn answers(
        &self,
        request: u32,
        agent: &'static str,
        model: Option<&str>,
        effort: Option<&str>,
    ) {
        self.update(request, |chat| {
            chat.agent = Some(agent);
            chat.model = model.map(str::to_owned);
            chat.effort = effort.map(str::to_owned);
            true
        });
    }

    /// The effort request `request` is asked with after all: the model may not take the one chosen.
    pub fn effort(&self, request: u32, effort: Option<&str>) {
        self.update(request, |chat| {
            if chat.effort.as_deref() == effort {
                return false;
            }
            chat.effort = effort.map(str::to_owned);
            true
        });
    }

    /// The model request `request` turned out to run on; `None` where nobody has said yet.
    pub fn runs_on(&self, request: u32, model: Option<&str>) {
        self.update(request, |chat| {
            if model.is_none() || chat.runs_on.as_deref() == model {
                return false;
            }
            chat.runs_on = model.map(str::to_owned);
            true
        });
    }

    /// How far what request `request` waits for is; `None` once that is over.
    pub fn progress(&self, request: u32, progress: Option<String>) {
        self.update(request, |chat| {
            if chat.progress == progress || chat.stop {
                return false;
            }
            chat.progress = progress;
            true
        });
    }

    /// The windows request `request` holds now.
    pub fn windows(&self, request: u32, windows: Vec<String>) {
        self.update(request, |chat| {
            if chat.windows == windows {
                return false;
            }
            chat.windows = windows;
            true
        });
    }

    /// Where request `request` works now: in `window`, on the workspace with this number.
    pub fn works_in(&self, request: u32, window: Option<Address>, workspace: Option<i64>) {
        self.update(request, |chat| {
            if (chat.window, chat.works_on) == (window, workspace) {
                return false;
            }
            (chat.window, chat.works_on) = (window, workspace);
            true
        });
    }

    fn secrets(&self) -> MutexGuard<'_, HashMap<u32, Secrets>> {
        self.secrets.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn aloud(&self) -> MutexGuard<'_, HashSet<u32>> {
        self.aloud.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The answer to request `request` will be read aloud.
    pub fn read_aloud(&self, request: u32) {
        self.aloud().insert(request);
    }

    /// Whether the answer to request `request`, which hasn't finished, will be read aloud.
    pub fn is_aloud(&self, request: u32) -> bool {
        self.aloud().contains(&request)
    }

    fn called(&self) -> MutexGuard<'_, HashMap<u32, Vec<String>>> {
        self.called.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The person calls `skills` by name in request `request`, besides those they did already.
    pub fn calls(&self, request: u32, skills: &[String]) {
        if skills.is_empty() {
            return;
        }
        let mut called = self.called();
        let its = called.entry(request).or_default();
        for skill in skills {
            if !its.contains(skill) {
                its.push(skill.clone());
            }
        }
    }

    /// The skills that request `request`, which hasn't finished, calls by name.
    pub fn called_in(&self, request: u32) -> Vec<String> {
        self.called().get(&request).cloned().unwrap_or_default()
    }

    /// `action` of request `request` was judged to type into a password field, or what may be one;
    /// `certain` says that it is one.
    pub fn judged_secret(&self, request: u32, action: &Action, certain: bool) {
        self.secrets()
            .entry(request)
            .or_default()
            .judged(action, certain);
    }

    /// `action` of request `request` was done; `secret` says whether it typed into such a field.
    pub fn done(&self, request: u32, action: &Action, secret: bool) {
        if let Some(secrets) = self.secrets().get_mut(&request) {
            secrets.done(action, secret);
        }
    }

    /// What `of` tells from the texts that request `request` put into password fields.
    pub fn by_secrets<T>(&self, request: Option<u32>, of: impl FnOnce(&Secrets) -> T) -> T {
        let all = self.secrets();
        match request.and_then(|r| all.get(&r)) {
            Some(secrets) => of(secrets),
            None => of(&Secrets::default()),
        }
    }

    /// `step` of request `request`, without those texts.
    pub fn step_without(&self, request: u32, step: &Value) -> Value {
        self.by_secrets(Some(request), |secrets| secrets.without(step))
    }

    /// What came of request `request`, without them.
    pub fn outcome_without(
        &self,
        request: u32,
        outcome: Result<Value, Stopped>,
    ) -> Result<Value, Stopped> {
        self.by_secrets(Some(request), |secrets| match outcome {
            Ok(result) => Ok(secrets.without(&result)),
            Err(stopped) => Err(Stopped {
                why: secrets.masked(&stopped.why),
                ..stopped
            }),
        })
    }

    /// Request `request` ended so: its windows are free.
    pub fn finish(&self, request: u32, outcome: &Result<Value, Stopped>) {
        self.secrets().remove(&request);
        self.aloud().remove(&request);
        self.called().remove(&request);
        self.update(request, |chat| {
            chat.state = match outcome {
                Ok(_) => State::Done,
                Err(stopped) => stopped.state,
            };
            chat.windows.clear();
            chat.progress = None;
            chat.answer = answer(outcome);
            true
        });
    }

    /// Whether another chat than request `request`'s runs, or did within `lately`: skyarch's bar
    /// has its words then.
    pub fn others(&self, request: Option<u32>, lately: Duration) -> bool {
        let list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        list.iter().any(|c| {
            Some(c.request) != request
                && (c.state.running() || c.changed.is_some_and(|at| at.elapsed() < lately))
        })
    }

    /// The conversation `request` was asked in, if any.
    pub fn chat_of(&self, request: u32) -> Option<String> {
        let list = self.snapshot();
        list.into_iter()
            .find(|c| c.request == request)
            .and_then(|c| c.chat)
    }

    /// The chats now, oldest first.
    pub fn snapshot(&self) -> Vec<Chat> {
        let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        prune(&mut list, Instant::now());
        list.clone()
    }

    fn update(&self, request: u32, f: impl FnOnce(&mut Chat) -> bool) {
        let mut f = Some(f);
        self.change(|list| {
            if let Some(chat) = list.iter_mut().find(|c| c.request == request)
                && let Some(f) = f.take()
                && f(chat)
            {
                chat.changed = Some(Instant::now());
            }
        });
    }

    /// Changes the list, and tells it. With the teller held all along, so that of two changes at once
    /// the last told is the last made; the list itself is free again while it is told.
    fn change(&self, f: impl FnOnce(&mut Vec<Chat>)) {
        let tell = self.tell.lock().unwrap_or_else(|e| e.into_inner());
        let json = {
            let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
            let before = serde_json::to_string(&*list).expect("chats serialize");
            let worked = works(&list);
            f(&mut list);
            prune(&mut list, Instant::now());
            let after = serde_json::to_string(&*list).expect("chats serialize");
            // Whether one works isn't all in the list, and who keeps the computer awake goes by it.
            (after != before || works(&list) != worked).then_some(after)
        };
        if let Some(json) = json
            && let Some(tell) = &*tell
        {
            tell(&json);
        }
    }
}

/// Drops chats that ended long ago, and the oldest that ended past [`MAX_CHATS`].
fn prune(list: &mut Vec<Chat>, now: Instant) {
    list.retain(|c| c.state.running() || c.changed.is_none_or(|at| now.duration_since(at) < KEEP));
    while list.len() > MAX_CHATS {
        match list.iter().position(|c| !c.state.running()) {
            Some(i) => {
                list.remove(i);
            }
            None => break,
        }
    }
}

fn steps(result: &Value) -> &[Value] {
    result["steps"].as_array().map_or(&[], Vec::as_slice)
}

/// The answer a request ended with, whole, if it had one.
pub fn last_answer(result: &Value) -> Option<&str> {
    let mut steps = steps(result).iter().rev();
    steps.find_map(|s| s["answer"].as_str())
}

/// A request's outcome, short: its last answer, what it did last, or why it stopped.
fn answer(outcome: &Result<Value, Stopped>) -> Option<String> {
    let text = match outcome {
        Err(e) if e.state == State::Failed => format!("stopped: {}", e.why),
        Err(e) => e.why.clone(),
        Ok(result) => {
            let said = || steps(result).iter().rev().find_map(|s| s["said"].as_str());
            last_answer(result).or_else(said)?.to_owned()
        }
    };
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(if text.chars().count() > MAX_ANSWER {
        text.chars().take(MAX_ANSWER - 1).collect::<String>() + "…"
    } else {
        text
    })
}

fn works(list: &[Chat]) -> bool {
    list.iter()
        .any(|c| matches!(c.state, State::Thinking | State::Acting) && !c.aside)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_read_aloud_until_it_ends() {
        let chats = Chats::default();
        chats.begin(1, Some("a"), (1, "1"), "What can you do?");
        assert!(!chats.is_aloud(1));
        chats.read_aloud(1);
        assert!(chats.is_aloud(1) && !chats.is_aloud(2));
        chats.finish(1, &Ok(json!({ "steps": [] })));
        assert!(!chats.is_aloud(1));
    }
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn what_is_over_doesnt_go_on() {
        assert_eq!(Stopped::over(false, false, true), Ok(()));
        let stopped = Stopped::over(true, true, false).unwrap_err();
        assert_eq!(stopped, Stopped::by_person());
        let partway = Stopped::over(true, false, true).unwrap_err();
        assert_eq!(partway.state, State::Stopped);
        assert_eq!(partway.logged, Some("the person stopped it partway"));
        let given_up = Stopped::over(false, true, false).unwrap_err();
        assert_eq!(given_up.state, State::Failed);
        assert!(given_up.why.starts_with("not done"));
        // Through the desktop's own error, a stop stays one.
        let through =
            |stopped: &Stopped| Stopped::from(crate::desktop::Error::from(stopped.clone()));
        assert_eq!(through(&partway), partway);
        let failed = Stopped::from(crate::desktop::Error::from("no window"));
        assert_eq!((failed.state, failed.logged), (State::Failed, None));
    }

    #[test]
    fn a_chat_goes_from_waiting_to_done_and_tells_each_change() {
        let chats = Chats::default();
        let told = Arc::new(Mutex::new(Vec::new()));
        let t = told.clone();
        chats.tell(Box::new(move |json| {
            t.lock().unwrap().push(json.to_owned())
        }));
        chats.begin(7, Some("c1"), (1, "1"), "summarize my inbox");
        assert!(!chats.working());
        chats.state(7, State::Thinking);
        chats.state(7, State::Thinking);
        assert!(chats.working());
        chats.windows(7, vec!["thunderbird".into()]);
        assert_eq!(
            chats.snapshot()[0].line(),
            "\"summarize my inbox\": thinking, in thunderbird"
        );
        let outcome =
            Ok(json!({ "steps": [{ "said": "Opened Thunderbird" }, { "answer": "3 new" }] }));
        chats.finish(7, &outcome);
        assert!(!chats.working());
        let chat = &chats.snapshot()[0];
        assert_eq!(chat.state, State::Done);
        assert!(chat.windows.is_empty());
        assert_eq!(chat.answer.as_deref(), Some("3 new"));
        // Begun, thinking (once: the same state again is no change), windows, done.
        assert_eq!(told.lock().unwrap().len(), 4);
        let shown = serde_json::to_value(chats.snapshot()).unwrap();
        assert_eq!(shown[0]["state"], "done");
        assert_eq!(shown[0]["chat"], "c1");
        assert!(shown[0].get("workspace_id").is_none());
    }

    #[test]
    fn a_job_that_goes_on_by_itself_is_no_work() {
        let chats = Arc::new(Chats::default());
        let told = Arc::new(Mutex::new(Vec::new()));
        let (t, all) = (told.clone(), Arc::downgrade(&chats));
        chats.tell(Box::new(move |_| {
            t.lock().unwrap().push(all.upgrade().unwrap().working());
        }));
        chats.begin(7, None, (1, "1"), "update the system");
        chats.state(7, State::Acting);
        chats.aside(Some(7), || {
            assert!(!chats.working());
            assert_eq!(chats.snapshot()[0].state, State::Acting);
            // How far it is changes nothing about that, and another request's work still counts.
            chats.progress(7, Some("Waiting for an administrator's password".into()));
            assert!(!chats.working());
            chats.begin(8, None, (1, "1"), "summarize my inbox");
            chats.state(8, State::Thinking);
            assert!(chats.working());
            chats.finish(8, &Ok(json!({ "steps": [] })));
        });
        assert!(chats.working());
        // Whoever keeps the computer awake is told each time.
        assert_eq!(
            *told.lock().unwrap(),
            [false, true, false, false, false, true, false, true]
        );
    }

    #[test]
    fn of_two_changes_at_once_the_last_told_is_the_last_made() {
        let chats = Chats::default();
        let told = Arc::new(Mutex::new(String::new()));
        let t = told.clone();
        chats.tell(Box::new(move |json| {
            // The bus takes its time, and the others wait for their turn.
            std::thread::sleep(Duration::from_micros(200));
            *t.lock().unwrap() = json.to_owned();
        }));
        for request in 0..8 {
            chats.begin(request, None, (1, "1"), "count");
        }
        for step in 0..100 {
            std::thread::scope(|scope| {
                for request in 0..8 {
                    let chats = &chats;
                    scope.spawn(move || chats.progress(request, Some(format!("{step} of 100"))));
                }
            });
            let now = serde_json::to_string(&chats.snapshot()).unwrap();
            assert_eq!(*told.lock().unwrap(), now);
        }
    }

    #[test]
    fn a_chat_says_who_answers_it() {
        let chats = Chats::default();
        chats.begin(7, Some("c1"), (1, "1"), "summarize my inbox");
        chats.answers(7, "claude-code", None, Some("high"));
        chats.runs_on(7, None);
        let told = || serde_json::to_value(chats.snapshot()).unwrap()[0].clone();
        assert_eq!(told()["agent"], "claude-code");
        assert_eq!(told()["effort"], "high");
        assert!(told()["model"].is_null() && told()["runs_on"].is_null());
        chats.runs_on(7, Some("claude-opus-5-5"));
        // Not told again, which takes nothing back.
        chats.runs_on(7, None);
        assert_eq!(told()["runs_on"], "claude-opus-5-5");
        // Another request has its own.
        chats.begin(8, Some("c2"), (1, "1"), "open kitty");
        chats.answers(8, "skyarch", Some("local/qwen"), Some("low"));
        // It takes none.
        chats.effort(8, None);
        let all = serde_json::to_value(chats.snapshot()).unwrap();
        assert_eq!(all[0]["agent"], "claude-code");
        assert_eq!(
            (&all[1]["agent"], &all[1]["model"]),
            (&json!("skyarch"), &json!("local/qwen"))
        );
        assert!(all[1]["effort"].is_null());
    }

    /// The shell's map of all workspaces puts it there, also once it has ended.
    #[test]
    fn a_chat_says_where_it_works() {
        let chats = Chats::default();
        chats.begin(7, Some("c1"), (1, "1"), "summarize my inbox");
        let told = || serde_json::to_value(chats.snapshot()).unwrap()[0].clone();
        assert!(told()["window"].is_null() && told()["works_on"].is_null());
        chats.works_in(7, None, Some(3));
        assert_eq!(
            (&told()["window"], &told()["works_on"]),
            (&Value::Null, &json!(3))
        );
        chats.works_in(7, Some(Address(0x55e3)), Some(3));
        chats.finish(7, &Ok(json!({ "steps": [] })));
        assert_eq!(
            (&told()["window"], &told()["works_on"]),
            (&json!("0x55e3"), &json!(3))
        );
        assert_eq!(told()["workspace"], "1", "where it was asked stays");
    }

    #[test]
    fn another_chat_counts_until_a_moment_after_it_ended() {
        let chats = Chats::default();
        let lately = Duration::from_secs(60);
        assert!(!chats.others(None, lately));
        chats.begin(1, Some("a"), (1, "1"), "summarize my inbox");
        assert!(!chats.others(Some(1), lately), "its own");
        assert!(chats.others(None, lately), "no request of its own");
        assert!(chats.others(Some(2), Duration::ZERO));
        chats.finish(1, &Ok(json!({ "steps": [] })));
        assert!(chats.others(Some(2), lately));
        assert!(!chats.others(Some(2), Duration::ZERO));
    }

    #[test]
    fn ended_chats_go_first_when_there_are_too_many() {
        let mut list: Vec<Chat> = (0..MAX_CHATS as u32 + 3)
            .map(|request| Chat {
                request,
                chat: None,
                workspace: "1".into(),
                workspace_id: 1,
                state: if request < 2 {
                    State::Acting
                } else {
                    State::Done
                },
                goal: String::new(),
                agent: None,
                model: None,
                effort: None,
                runs_on: None,
                windows: Vec::new(),
                window: None,
                works_on: None,
                progress: None,
                answer: None,
                changed: Some(Instant::now()),
                stop: false,
                aside: false,
            })
            .collect();
        prune(&mut list, Instant::now());
        assert_eq!(list.len(), MAX_CHATS);
        assert!(list.iter().any(|c| c.request == 0) && list.iter().any(|c| c.request == 1));
        prune(&mut list, Instant::now() + KEEP);
        assert_eq!(list.len(), 2, "only the running ones outlast KEEP");
    }

    #[test]
    fn a_declined_chat_did_not_fail() {
        let ended = |stopped: Stopped| {
            let chats = Chats::default();
            chats.begin(1, None, (1, "1"), "delete it");
            chats.finish(1, &Err(stopped));
            let chat = chats.snapshot().remove(0);
            assert!(!chat.state.running());
            (json!(chat.state), chat.answer.unwrap())
        };
        let no = "you declined: Press Enter on kitty";
        assert_eq!(
            ended(Stopped::declined(no.into())),
            (json!("declined"), no.into())
        );
        assert_eq!(
            ended("no model".into()),
            (json!("failed"), "stopped: no model".into())
        );
        assert_eq!(ended(Stopped::by_person()).0, json!("stopped"));
    }

    #[test]
    fn only_a_running_request_stops() {
        let chats = Chats::default();
        chats.begin(1, None, (1, "1"), "write a mail");
        chats.begin(2, None, (1, "1"), "play some jazz");
        assert!(chats.stop(1));
        assert!(chats.stopping(1) && !chats.stopping(2));
        assert!(!chats.stop(3), "never asked");
        chats.finish(2, &Ok(json!({})));
        assert!(!chats.stop(2), "over");
    }

    #[test]
    fn a_stop_shows_at_once_until_the_request_ends() {
        let chats = Chats::default();
        chats.begin(1, None, (1, "1"), "open the settings");
        chats.progress(1, Some("Starting Settings".into()));
        assert!(chats.stop(1));
        assert_eq!(chats.snapshot()[0].progress.as_deref(), Some(STOPPING));
        // A step that was under way ends, and says so.
        chats.progress(1, Some("Started Settings".into()));
        assert_eq!(chats.snapshot()[0].progress.as_deref(), Some(STOPPING));
        // Whatever that step came to, the person stopped it.
        let failed = Stopped::from("no window opened".to_owned());
        assert_eq!(failed.or_by_person(chats.stopping(1)).state, State::Stopped);
    }

    #[test]
    fn a_stop_that_comes_before_the_request_begins_counts() {
        let chats = Chats::default();
        assert!(!chats.stop(1), "no such number yet");
        chats.queue(1);
        chats.queue(2);
        assert!(chats.stop(1));
        assert!(!chats.stopping(1), "not running yet");
        for request in [1, 2] {
            chats.begin(request, None, (1, "1"), "write a mail");
        }
        assert!(chats.stopping(1) && !chats.stopping(2));
        chats.finish(1, &Err(Stopped::by_person()));
        assert!(!chats.stop(1), "over");
        // One that never began.
        chats.queue(3);
        chats.drop_queued(3);
        assert!(!chats.stop(3));
    }

    #[test]
    fn a_long_error_is_cut() {
        let outcome = Err("x ".repeat(200).into());
        let answer = answer(&outcome).unwrap();
        assert!(answer.starts_with("stopped: x x"));
        assert_eq!(answer.chars().count(), MAX_ANSWER);
    }
}
