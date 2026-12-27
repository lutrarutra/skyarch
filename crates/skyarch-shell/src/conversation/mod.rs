//! The conversations with the agent: ask in words, and see the agent's steps and answers as they
//! come.
//!
//! Chats belong to workspaces: each workspace has its own, as many as you start, and a chat
//! started on workspace 1 shows only there. Two ways to see them:
//!
//! - The floating card (`card`), shown and hidden with Super+Space (the shell's
//!   `toggle-conversation` action): the chats of the workspace you're on, one tab each, the one
//!   last chosen in front. Typing there also searches (`search`, `quick`): settings pages, apps
//!   and files show as suggestions under the field; Tab moves to them, and choosing one opens it
//!   and hides the card. So does turning to something else (`away`). Ctrl+Enter asks in a new chat. Its field can also be for
//!   the person's own developer agent (`develop`). Where the card was dragged to is kept in `~/.config/skyarch/shell`
//!   (`[Conversation] Place=left;bottom`, its margins).
//! - Pinned chats (`pinned`): a chat opened as a window that stays. The card still shows the same
//!   chat, and asking in either works. Several chats can be pinned.
//!
//! The chats live in the shell (`chat`), and each view follows its chat's changes. The daemon
//! keeps each chat's earlier exchanges as the model's context: requests are asked in a chat, typed (`Send` of
//! `ai.skyarch.Messages1`) or spoken (`AskIn` of `ai.skyarch.Voice1`), by a name unique to this run of the shell.
//! Chats last until the shell stops.
//!
//! What is sent while the chat's agent works, spoken or typed, is a message for it (`messages`): it waits in the
//! chat, can be changed or removed, and is an ordinary one once the agent has it. The views stay as they are then.
//!
//! Once a request that was sent from the card is taken up, the card hides, and a pinned window it was sent
//! from gives the focus back to the window before it: the person is done there, and sees what the agent
//! works on. A request from elsewhere (a terminal, another program, a skill's schedule) moves neither: the
//! person may be typing there (`sent`). Nor does one that was spoken. The agent doesn't need the keyboard, its keys go to its window by
//! address. Meanwhile a small sheet that clicks pass through (`progress`) shows its latest steps, on the
//! chat's workspace only; of several that run there, those of the one taken up last (`running`). When a request asked in a chat
//! ends with words for the person (an answer, or why it stopped), its chat comes back: the card
//! opens on it, or its pinned window comes forward. One that ends in actions alone doesn't.
//!
//! When a limit of the plan a chat's agent works on gets near or is reached, the chat says so
//! under its last exchange, once until the limit resets (`usage::Warned`).
//!
//! The bar marks each workspace by what its chats do ([`Mark`]): yellow while one waits for the
//! person's approval, a turning ring while one works, and red or blue for a request that ended in an error
//! or done while the person was on another workspace, until they go there.

mod attach;
mod away;
mod card;
mod chat;
mod develop;
mod messages;
mod pill;
mod pinned;
mod progress;
mod quick;
mod running;
mod search;
mod sent;
mod skills;
mod standing;
mod view;

pub use away::Elsewhere;
pub use card::{free_area, free_size};
pub use progress::{Progress, by_name, pass_through};
pub use view::short_model;
/// For the gallery (`usage::gallery`).
#[cfg(test)]
pub use view::{ChatView, ModelChip};

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use async_channel::Sender;
use gtk::prelude::FileExt;
use gtk::{Application, ApplicationWindow, gio, glib};
use skyarch_apps::coding::{self, Aim, Handed};
use skyarch_hypr::{Address, Instance, lua_string};
use skyarch_skills::SkillKind;

use crate::apart;
use crate::cover::{Goes, Look, Screen};
use crate::password;
use crate::picture;
use crate::runs::{Id, Run};
use crate::sign::Sign;
use crate::tasks::{self, Tasks};
use crate::usage::{self, Usage, Warned};
use crate::watch::{self, Agent, Answering, Approval, Asked, Request, Said, Update, Workspaces};
use attach::Attached;
use card::{Actions, Card, Told};
pub use chat::Chat;
use chat::{Exchange, State};
use develop::{Develops, Picked, Start};
use pinned::Pinned;
use quick::Quick;
use running::Running;
use search::{Files, Suggestion, Target};
use sent::{Sent, View};
#[cfg(not(test))]
use view::ChatView;
use view::{Ask, Uncover, Where};

/// The shell's action that shows the card for a developer agent to write a skill. It starts none.
pub const WRITE_SKILL: &str = "write-skill";
/// As it, for one that changes skyarch itself.
pub const CHANGE_SKYARCH: &str = "change-skyarch";

/// As it, for one that draws icons for the apps, with the beginning of the wish.
pub const DRAW_ICONS: &str = "draw-icons";

/// What a workspace's chats show in the bar; of several, the greatest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    /// A request ended done while the person was elsewhere, and they haven't been back: blue, as unread.
    Done,
    /// A request is queued or being worked on: a turning ring.
    Working,
    /// A request ended in an error while the person was elsewhere: red.
    Failed,
    /// An action of a request waits for the person's approval: yellow.
    Waiting,
}

impl Mark {
    pub fn sign(self) -> Sign {
        match self {
            Mark::Done => Sign::Unread,
            Mark::Working => Sign::Works,
            Mark::Failed => Sign::Failed,
            Mark::Waiting => Sign::Waits,
        }
    }
}

/// The marks, by the workspace's name; a workspace without one isn't listed.
pub type Marks = HashMap<String, Mark>;

type MarksWatcher = Box<dyn Fn(&Marks)>;

/// How long after a request ended what its agent says of its limits is still about it: they are
/// read right after a turn.
const AFTER_TURN: Duration = Duration::from_secs(60);

/// How many spoken requests may wait to be made out.
const SPOKEN: usize = 8;

/// By when the daemon mostly is there, at the start of the session.
const COMES_UP: Duration = Duration::from_secs(8);

const GROUP: &str = "Conversation";
const PLACE: &str = "Place";

/// Where the person was when they began to say a request.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Spot {
    workspace: String,
    /// The chat in front there, if there was one.
    chat: Option<String>,
}

/// The [`Spot`]s of the latest requests that were begun to be spoken, by the requests' numbers, which
/// only go up while the daemon runs.
#[derive(Debug, Default)]
struct Spots(VecDeque<(u32, Spot)>);

impl Spots {
    fn begun(&mut self, utterance: u32, spot: Spot) {
        // After a restart the daemon counts from 1 again: what it had begun before is lost.
        self.0.retain(|(n, _)| *n < utterance);
        self.0.push_back((utterance, spot));
        let over = self.0.len().saturating_sub(SPOKEN);
        self.0.drain(..over);
    }

    fn take(&mut self, utterance: u32) -> Option<Spot> {
        let at = self.0.iter().position(|(n, _)| *n == utterance)?;
        self.0.remove(at).map(|(_, spot)| spot)
    }
}

pub struct Conversation {
    app: Application,
    updates: Sender<Update>,
    /// Every chat, of every workspace, oldest first.
    chats: RefCell<Vec<Rc<Chat>>>,
    /// The chat in front on each workspace, by the workspace's name.
    front: RefCell<HashMap<String, String>>,
    /// The workspace the person is on.
    workspace: RefCell<String>,
    /// The chat each request that is being spoken is for: the one that was in front when it was begun.
    spots: RefCell<Spots>,
    /// The chat in front, as the daemon was last told.
    told_front: RefCell<Option<String>>,
    /// Numbers chats for their names.
    next: Cell<u32>,
    card: RefCell<Option<Rc<Card>>>,
    pinned: RefCell<Vec<Pinned>>,
    progress: Progress,
    /// The map of all workspaces is over the screen, and whether an answer came for the card meanwhile.
    aside: Cell<bool>,
    answered_beneath: Cell<bool>,
    /// The requests taken up: which one the progress sheet shows.
    running: RefCell<Running>,
    /// The request that has the view it was sent from step aside.
    sent: RefCell<Sent>,
    /// What became of messages before their numbers were known here.
    early: RefCell<HashMap<Id, Request>>,
    /// The installed apps, and what starts them.
    tasks: Rc<Tasks>,
    /// The files the quick search looks through.
    files: RefCell<Files>,
    /// The agent as last reported, for the model chips of surfaces made later.
    agent: RefCell<Agent>,
    /// What the agents have used, as last reported.
    usage: RefCell<Usage>,
    /// The chat each agent last worked in, by the agent's ID, and when its request ended; None
    /// while it works.
    worked: RefCell<HashMap<String, (String, Option<Instant>)>>,
    /// The usage limits the chats were told about.
    warned: RefCell<Warned>,
    /// The actions waiting for approval, oldest first.
    approvals: RefCell<Vec<Approval>>,
    /// What the agents ask the person.
    asked: RefCell<Vec<Asked>>,
    /// The chats whose last request ended while the person was on another workspace, and
    /// whether it failed; each is forgotten when they go to its workspace.
    unseen: RefCell<HashMap<String, bool>>,
    /// The chats that ended with words while the person was in another one in the card, and whether they
    /// failed: their tabs say so until they are in front.
    unread: RefCell<HashMap<String, bool>>,
    /// The chat whose answer comes once the password isn't asked for any more, nor anything drawn for a
    /// picture; and whether it failed.
    later: RefCell<Option<(String, bool)>>,
    /// The marks as last told, and who is told.
    marks: RefCell<Marks>,
    marks_watcher: RefCell<Option<MarksWatcher>>,
    /// The runs of the daemon that are gone.
    gone: RefCell<BTreeSet<Run>>,
    /// Who is told that nothing of the card is over the approval any more.
    uncovered: RefCell<Option<Rc<dyn Fn()>>>,
    /// Who is told that the card lies over what was on the screen before it.
    came: RefCell<Option<Rc<dyn Fn()>>>,
    /// What each chat's approvals ask at a yes.
    uncover: RefCell<Option<Uncover>>,
    /// Who is told that the card goes.
    going: RefCell<Option<Goes>>,
    /// Something to set up, until the person takes it or sends it away.
    offered: RefCell<Option<Offer>>,
    /// When the shell began, and whether the daemon has been there since.
    began: Instant,
    has_run: Cell<bool>,
}

/// A line in the card with a button *Set up*, and what that does.
type Offer = (String, Rc<dyn Fn()>);

impl Conversation {
    pub fn new(app: &Application, updates: Sender<Update>, tasks: Rc<Tasks>) -> Rc<Conversation> {
        let conversation = Rc::new(Conversation {
            app: app.clone(),
            updates,
            chats: RefCell::default(),
            front: RefCell::default(),
            workspace: RefCell::new(watch::workspace_now().unwrap_or_else(|| "1".into())),
            spots: RefCell::default(),
            told_front: RefCell::default(),
            next: Cell::new(1),
            card: RefCell::default(),
            pinned: RefCell::default(),
            progress: Progress::new(app),
            aside: Cell::default(),
            answered_beneath: Cell::default(),
            running: RefCell::default(),
            sent: RefCell::default(),
            early: RefCell::default(),
            tasks,
            files: RefCell::default(),
            agent: RefCell::default(),
            usage: RefCell::default(),
            worked: RefCell::default(),
            warned: RefCell::default(),
            approvals: RefCell::default(),
            asked: RefCell::default(),
            unseen: RefCell::default(),
            unread: RefCell::default(),
            later: RefCell::default(),
            marks: RefCell::default(),
            marks_watcher: RefCell::default(),
            gone: RefCell::default(),
            uncovered: RefCell::default(),
            came: RefCell::default(),
            uncover: RefCell::default(),
            going: RefCell::default(),
            offered: RefCell::default(),
            began: Instant::now(),
            has_run: Cell::default(),
        });
        let weak = Rc::downgrade(&conversation);
        glib::timeout_add_local_once(COMES_UP, move || {
            if let Some(conversation) = weak.upgrade() {
                conversation.show_off();
            }
        });
        conversation
    }

    /// Offers something in the card, under its header: `act` is what the button *Set up* does.
    pub fn offer(self: &Rc<Self>, words: &str, act: Rc<dyn Fn()>) {
        *self.offered.borrow_mut() = Some((words.to_owned(), act));
        if let Some(card) = self.card.borrow().as_ref() {
            self.show_offer(card);
        }
    }

    fn show_offer(self: &Rc<Self>, card: &Rc<Card>) {
        let Some((words, act)) = self.offered.borrow().clone() else {
            return;
        };
        let this = Rc::downgrade(self);
        card.show_offer(&words, move |taken| {
            if let Some(this) = this.upgrade() {
                this.offered.take();
            }
            if taken {
                act();
            }
        });
    }

    /// Calls `uncovered` whenever the card no longer covers the approval over the windows.
    pub fn connect_uncovered(&self, uncovered: impl Fn() + 'static) {
        *self.uncovered.borrow_mut() = Some(Rc::new(uncovered));
    }

    /// Calls `goes` just before the card or the progress sheet goes.
    pub fn connect_goes(&self, goes: Goes) {
        self.progress.going().connect(goes.clone());
        if let Some(card) = self.card.borrow().as_ref() {
            card.going().connect(goes.clone());
        }
        *self.going.borrow_mut() = Some(goes);
    }

    /// Has the approvals in the chats ask `uncover` at each yes.
    pub fn connect_covered(&self, uncover: Uncover) {
        self.each_view(|view| view.connect_covered(uncover.clone()));
        *self.uncover.borrow_mut() = Some(uncover);
    }

    fn each_view(&self, act: impl Fn(&ChatView)) {
        if let Some(card) = self.card.borrow().as_ref() {
            act(card.view());
        }
        for window in self.pinned.borrow().iter() {
            act(window.view());
        }
    }

    /// `window`, one of the shell's layers with `drawn` on it, goes: the approvals under it in the chats can
    /// be read only from now on.
    pub fn goes(&self, screen: Option<&Screen>, window: &ApplicationWindow, drawn: &gtk::Widget) {
        self.each_view(|view| view.goes(screen, |look| look.is_under(window, drawn)));
    }

    /// Whether an approval shows in a chat.
    pub fn asks(&self) -> bool {
        let asks = Cell::new(false);
        self.each_view(|view| asks.set(asks.get() || view.asks()));
        asks.get()
    }

    /// A menu has gone, and where it was isn't known.
    pub fn menu_gone(&self) {
        self.each_view(ChatView::uncovered);
    }

    /// Calls `came` whenever the card has come up, or was put elsewhere: it is over what was there.
    pub fn connect_came(&self, came: impl Fn() + 'static) {
        *self.came.borrow_mut() = Some(Rc::new(came));
    }

    /// Calls `watcher` with the workspaces' marks now, and again whenever they change.
    pub fn connect_marks(&self, watcher: impl Fn(&Marks) + 'static) {
        watcher(&self.marks.borrow());
        *self.marks_watcher.borrow_mut() = Some(Box::new(watcher));
    }

    /// The actions waiting for approval: each shows in its request's chat, whose workspace is
    /// marked.
    pub fn show_approvals(&self, waiting: &[Approval]) {
        if *self.approvals.borrow() == waiting {
            return;
        }
        *self.approvals.borrow_mut() = waiting.to_vec();
        if waiting.is_empty() {
            self.progress.comes_back();
        }
        // The one over the windows may be another now, or larger.
        if let Some(card) = self.card.borrow().as_ref() {
            card.look_over_soon();
        }
        self.place_approvals();
        self.update_marks();
    }

    /// What the agents ask the person: each request's chat says that it waits, and its workspace is
    /// marked.
    pub fn show_questions(&self, asked: &[Asked]) {
        if *self.asked.borrow() == asked {
            return;
        }
        *self.asked.borrow_mut() = asked.to_vec();
        self.place_approvals();
        self.update_marks();
    }

    /// How far the requests are that say so, by number: each chat shows its own.
    pub fn show_far(&self, progress: &BTreeMap<Id, String>) {
        let chats = self.chats.borrow().clone();
        for chat in chats {
            for id in chat.show_progress(progress) {
                self.show_progress(&chat, id);
            }
        }
    }

    /// Has each chat show its requests' approvals, and which wait for answers.
    fn place_approvals(&self) {
        let waiting = self.approvals.borrow().clone();
        let asking: Vec<Id> = self
            .asked
            .borrow()
            .iter()
            .filter_map(|a| a.request)
            .collect();
        let chats = self.chats.borrow().clone();
        for chat in chats {
            let mut changed = chat.show_approvals(&waiting);
            changed.extend(chat.show_asks(&asking));
            for id in changed {
                self.show_progress(&chat, id);
            }
        }
    }

    /// The daemon's `run` is gone (None: whichever there was): what it was asked is over.
    fn gone(&self, run: Option<Run>) {
        self.gone.borrow_mut().extend(run);
        self.early.borrow_mut().clear();
        let chats = self.chats.borrow().clone();
        let mut lost = false;
        for chat in chats {
            // Not marked on its workspace: mostly the person stopped the daemon.
            lost |= chat.gone(run);
        }
        for (_, ended) in self.worked.borrow_mut().values_mut() {
            ended.get_or_insert_with(Instant::now);
        }
        if lost {
            self.show_what_runs(None);
        }
    }

    /// What has the keyboard before the floating card came or went: the window for the password, or what an
    /// area is drawn on.
    pub fn keyboard_changed(&self) {
        let card = self.card.borrow().clone();
        if let Some(card) = &card {
            card.take_keyboard();
        }
        if asks_first() {
            return;
        }
        // An answer that waited for that.
        let Some((id, failed)) = self.later.take() else {
            return;
        };
        let Some(chat) = self.chat(&id) else { return };
        let workspace = self.workspace.borrow().clone();
        let elsewhere = chat.workspace != workspace;
        // Opened meanwhile, on another chat: that one stays in front, as in `finished`.
        if elsewhere || card.as_ref().is_some_and(|card| card.is_shown()) {
            if elsewhere || self.front_chat().id != id {
                self.marks_ended(id, failed);
            }
            return;
        }
        self.front.borrow_mut().insert(workspace, id);
        self.refresh();
        if let Some(card) = card {
            card.show();
        }
    }

    /// Says that a chat ended which isn't brought up: in its tab, or on its workspace if that isn't this one.
    fn marks_ended(&self, id: String, failed: bool) {
        let here = (self.chat(&id)).is_some_and(|chat| chat.workspace == *self.workspace.borrow());
        if here {
            self.unread.borrow_mut().insert(id, failed);
            self.refresh();
        } else {
            self.unseen.borrow_mut().insert(id, failed);
            self.update_marks();
        }
    }

    /// Whether the floating card shows.
    pub fn is_up(&self) -> bool {
        self.card.borrow().as_ref().is_some_and(|card| card.is_up())
    }

    /// Shows or hides the floating card.
    pub fn toggle(self: &Rc<Self>) {
        if password::is_up() {
            return;
        }
        let card = self.card();
        if card.is_shown() {
            card.hide();
        } else {
            // What the person opens it for now isn't what was sent before.
            self.sent.borrow_mut().goes_on(&View::Card);
            self.refresh();
            card.show();
            // An answer that waited is seen now, and doesn't bring the card up a second time.
            let front = self.front_chat().id.clone();
            self.later.borrow_mut().take_if(|(id, _)| *id == front);
        }
    }

    /// Shows the card with its field for programming, or has it ask again.
    pub fn toggle_develop(self: &Rc<Self>) {
        if password::is_up() {
            return;
        }
        if self.is_shown() {
            // The shortcut was for the card.
            self.answered();
            self.card().view().toggle_develop();
        } else {
            self.toggle();
            self.card().view().set_develops(true);
        }
    }

    /// Shows the card with its field for a developer agent that makes `aim`.
    pub fn develop_for(self: &Rc<Self>, aim: Aim) {
        if password::is_up() {
            return;
        }
        if !self.is_shown() {
            self.toggle();
        }
        self.card().view().develops_for(aim);
    }

    /// The same, to have the skill `id` of the kind `kind` changed.
    pub fn change_skill(self: &Rc<Self>, kind: SkillKind, id: &str) {
        if password::is_up() {
            return;
        }
        self.develop_for(Aim::Skill(kind));
        self.card().view().changes_skill(kind, id);
    }

    /// The same for icons, with `words` in the field, from where the person goes on. Any program can ask the shell for it,
    /// so it is one line and no longer than a wish; it sends nothing.
    pub fn draws_icons(self: &Rc<Self>, words: &str) {
        const LONGEST: usize = 400;
        if password::is_up() {
            return;
        }
        self.develop_for(Aim::Icons);
        let words = words.chars().filter(|c| !c.is_control()).take(LONGEST);
        let words: String = words.collect();
        self.card().view().begins(words.trim_start());
    }

    fn is_shown(&self) -> bool {
        let card = self.card.borrow();
        card.as_ref().is_some_and(|card| card.is_shown())
    }

    /// Something happened outside the card: it hides if the person turned to that. A window they
    /// opened then gets the keyboard, which the card kept from it.
    pub fn elsewhere(&self, what: &Elsewhere) {
        let Some(card) = self.card.borrow().clone() else {
            return;
        };
        // Also what was asked elsewhere, and what the daemon hasn't taken up yet.
        let working =
            self.agent.borrow().working || self.chats.borrow().iter().any(|chat| chat.is_running());
        if !card.leaves(what, &self.workspace.borrow(), working) {
            return;
        }
        card.leave();
        if let Elsewhere::Opened { window, .. } = what
            && let Ok(hyprland) = Instance::find()
        {
            focus_window(&hyprland, window);
        }
    }

    /// Another surface of the shell was asked for: the card makes room.
    pub fn make_room(&self) {
        if let Some(card) = self.card.borrow().as_ref()
            && card.is_up()
        {
            card.leave();
        }
    }

    /// Nothing of it comes up while the map of all workspaces is there (`aside`). After, the answer that came
    /// meanwhile does, if the person `stays` on this workspace.
    pub fn set_aside(&self, aside: bool, stays: bool) {
        self.aside.set(aside);
        if aside {
            self.make_room();
        }
        self.show_what_runs(None);
        if !aside && self.answered_beneath.take() {
            let card = self.card.borrow().clone();
            match card.filter(|_| stays) {
                Some(card) => self.brings(&card, self.front_chat().id.clone(), false),
                None => {
                    let chat = self.front_chat().id.clone();
                    self.unread.borrow_mut().insert(chat, false);
                    self.refresh();
                }
            }
        }
    }

    /// What request `id` does now, in words, if it was asked in a chat here and has begun.
    pub fn step(&self, id: Id) -> Option<String> {
        let exchange = self.by_request(id)?.exchange(id)?;
        let last = exchange.steps.last().map(|step| step.brief().text);
        exchange.progress.or(last)
    }

    /// Hides the card and the progress sheet where they cover some of an approval, and says whether one did:
    /// a yes was for something the person couldn't see.
    pub fn uncover(&self, look: Option<&Look>) -> bool {
        let card = self.card.borrow().clone();
        card.is_some_and(|card| card.uncover(look)) | self.progress.uncover(look)
    }

    /// The person answered an approval with a shortcut.
    pub fn answered(&self) {
        if let Some(card) = self.card.borrow().as_ref() {
            card.was_ours();
        }
    }

    /// The person moved to another workspace: the card shows its chats.
    pub fn show_workspaces(self: &Rc<Self>, workspaces: &Workspaces) {
        if *self.workspace.borrow() == workspaces.current {
            return;
        }
        *self.workspace.borrow_mut() = workspaces.current.clone();
        // What ended there is seen now.
        let chats = self.chats.borrow();
        self.unseen.borrow_mut().retain(|id, _| {
            chats
                .iter()
                .any(|c| c.id == *id && c.workspace != workspaces.current)
        });
        drop(chats);
        self.refresh();
        self.update_marks();
        self.show_what_runs(None);
    }

    /// Has the card say that the agent is off, if it is: at the start only once the daemon has had the
    /// time to come up.
    fn show_off(&self) {
        let known = self.has_run.get() || self.began.elapsed() >= COMES_UP;
        if let Some(card) = self.card.borrow().as_ref() {
            card.show_off(known && !self.agent.borrow().running);
        }
    }

    /// Which model the agent asks, if any.
    pub fn show_model(&self, agent: &Agent) {
        if let Some(card) = self.card.borrow().as_ref() {
            card.show_model(agent);
        }
        for pinned in self.pinned.borrow().iter() {
            pinned.show_model(agent);
        }
        *self.agent.borrow_mut() = agent.clone();
        if agent.running {
            self.has_run.set(true);
        }
        self.show_off();
        let chats = self.chats.borrow().clone();
        for chat in chats {
            for id in chat.show_answering(&agent.answering) {
                self.show_progress(&chat, id);
            }
        }
    }

    /// Who request `id`, just taken up in `chat`, is answered by: as the daemon says, or before it
    /// has, as the chat asks for.
    fn answering(&self, chat: &Chat, id: Id) -> Answering {
        let told = self.agent.borrow().answering.get(&id).cloned();
        told.unwrap_or_else(|| {
            let choice = chat.choice().unwrap_or_default();
            Answering {
                agent: self.agent_of(chat),
                model: choice.model,
                effort: choice.effort,
                runs_on: None,
            }
        })
    }

    /// What the agents' plans still allow, and what was spent.
    pub fn show_usage(&self, usage: &Usage) {
        if let Some(card) = self.card.borrow().as_ref() {
            card.show_usage(usage);
        }
        for pinned in self.pinned.borrow().iter() {
            pinned.show_usage(usage);
        }
        *self.usage.borrow_mut() = usage.clone();
        self.warn();
    }

    /// Says in the chat an agent works in, or just did, that a limit of its plan is near or
    /// reached, unless that was said.
    fn warn(&self) {
        let usage = self.usage.borrow();
        for (agent, (chat, ended)) in self.worked.borrow().iter() {
            if ended.is_some_and(|at| at.elapsed() > AFTER_TURN) {
                continue;
            }
            if let (Some(account), Some(chat)) = (usage.account(agent), self.chat(chat)) {
                let now = usage::now();
                let warnings = self.warned.borrow_mut().take(account, now, usage::moment);
                for warning in &warnings {
                    chat.warn(warning);
                }
            }
        }
    }

    /// The ID of the agent that answers in `chat`.
    fn agent_of(&self, chat: &Chat) -> String {
        chat.choice().map_or_else(
            || self.agent.borrow().default_agent.clone(),
            |choice| choice.agent,
        )
    }

    /// How a request goes.
    pub fn request(self: &Rc<Self>, request: &Request) {
        match request {
            Request::Asked {
                chat,
                key,
                id,
                waits,
            } => {
                if let Some(chat) = self.chat(chat) {
                    chat.sent(*key, *id);
                    chat.waits(*key, *waits);
                    // It is taken up at any time, when the person may be typing again or about to change it.
                    if waits.is_some() {
                        self.sent.borrow_mut().taken_up(&chat.id, *key);
                    }
                    // The agent may have had it before the answer came.
                    let told = self.early.borrow_mut().remove(id);
                    if let Some(told) = told {
                        self.request(&told);
                    }
                    self.place_approvals();
                    // Its answer may come after its end was told.
                    if self.gone.borrow().contains(&id.run) {
                        self.gone(Some(id.run));
                    }
                }
            }
            Request::NotSent { chat, key, error } => {
                if let Some(chat) = self.chat(chat)
                    && chat.not_sent(*key, error)
                {
                    self.ended(&chat, true);
                }
            }
            Request::Lost { chat, key } => {
                if let Some(chat) = self.chat(chat) {
                    chat.lost(*key);
                }
            }
            Request::Gone(run) => self.gone(*run),
            Request::Waits { chat, key, waits } => {
                if let Some(chat) = self.chat(chat) {
                    chat.waits(*key, *waits);
                }
            }
            Request::Had { chat, key } => {
                if let Some(chat) = self.chat(chat) {
                    chat.edited(*key, None);
                }
            }
            Request::Removed { chat, key } => {
                if let Some(chat) = self.chat(chat) {
                    chat.remove(*key);
                }
            }
            Request::Read { message, id } => {
                let Some(chat) = self.by_request(*message) else {
                    self.early.borrow_mut().insert(*message, request.clone());
                    return;
                };
                let key = chat.exchange(*message).map(|e| e.key);
                chat.read(*message, *id);
                if let Some(key) = key {
                    self.running.borrow_mut().started(&chat, key);
                }
                self.place_approvals();
                self.show_progress(&chat, *id);
            }
            Request::Unsent { message } => match self.by_request(*message) {
                Some(chat) => chat.unsent(*message),
                None => {
                    self.early.borrow_mut().insert(*message, request.clone());
                }
            },
            // A developer agent's use of the desktop is no message of a chat's: the bar and the map show it.
            Request::Started { actor, .. } if actor.starts_with("develop/") => {}
            Request::Started { id, text, actor } => {
                // Ours by number, or asked here and started before the number came back; one
                // asked elsewhere (a terminal, a voice) shows in the chat in front here.
                let chat = self
                    .by_request(*id)
                    .or_else(|| waiting_for(&self.chats.borrow(), text, actor))
                    .unwrap_or_else(|| self.front_chat());
                let new = chat.is_empty();
                chat.started(*id, text, actor);
                let mut from = None;
                if let Some(exchange) = chat.exchange(*id) {
                    self.running.borrow_mut().started(&chat, exchange.key);
                    from = self.sent.borrow_mut().taken_up(&chat.id, exchange.key);
                }
                chat.show_answering(&BTreeMap::from([(*id, self.answering(&chat, *id))]));
                self.worked
                    .borrow_mut()
                    .insert(self.agent_of(&chat), (chat.id.clone(), None));
                self.warn();
                // An approval may have been told before the start was.
                self.place_approvals();
                if let Some(from) = from.filter(|_| !chat.is_editing()) {
                    self.step_aside(&from);
                }
                if new {
                    // Its first request names it.
                    self.refresh();
                }
                self.show_progress(&chat, *id);
            }
            Request::Step { id, step } => {
                if let Some(chat) = self.by_request(*id) {
                    chat.step(*id, step);
                    self.show_progress(&chat, *id);
                }
            }
            Request::Finished {
                id,
                ok,
                declined,
                result,
            } => {
                if let Some(chat) = self.by_request(*id) {
                    if *declined {
                        // The person ended it, by a no or by stopping it: nothing is left for them to
                        // see.
                        chat.declined(*id, result);
                        self.unseen.borrow_mut().remove(&chat.id);
                    } else {
                        chat.finished(*id, *ok, result);
                        self.ended(&chat, !ok);
                    }
                    for (worked, ended) in self.worked.borrow_mut().values_mut() {
                        if *worked == chat.id && ended.is_none() {
                            *ended = Some(Instant::now());
                        }
                    }
                    self.finished(&chat, *id);
                }
            }
        }
        self.update_marks();
    }

    /// A request of `chat` ended: unseen if the person is on another workspace.
    fn ended(&self, chat: &Chat, failed: bool) {
        if chat.workspace != *self.workspace.borrow() {
            self.unseen.borrow_mut().insert(chat.id.clone(), failed);
        }
    }

    /// Every request that waits for the person.
    fn waiting(&self) -> Vec<Waiting> {
        let approvals = self.approvals.borrow();
        let asked = self.asked.borrow();
        let approvals = approvals.iter().map(|a| (a.request, a.workspace.clone()));
        let asked = asked.iter().map(|a| (a.request, a.workspace.clone()));
        approvals.chain(asked).collect()
    }

    /// Works the marks out again, and tells them if they changed.
    fn update_marks(&self) {
        let marks = marks(&self.chats.borrow(), &self.waiting(), &self.unseen.borrow());
        if *self.marks.borrow() == marks {
            return;
        }
        *self.marks.borrow_mut() = marks;
        if let Some(watcher) = self.marks_watcher.borrow().as_ref() {
            watcher(&self.marks.borrow());
        }
    }

    /// Asks `text`, sent `from` there, in `chat`.
    fn ask(
        self: &Rc<Self>,
        from: &View,
        chat: &Rc<Chat>,
        text: String,
        attached: Vec<Attached>,
        goes: Where,
    ) {
        let apart = (goes == Where::Apart).then(|| self.next()).flatten();
        let started;
        let chat = match (goes, apart) {
            (Where::Here, _) => chat,
            // Super+Enter in the card: on a workspace of its own, where the person goes. Before it is asked, as
            // the agent works where they are.
            (Where::Apart, Some(number)) => {
                if let Some(card) = self.card.borrow().as_ref() {
                    card.leave();
                }
                let workspace = number.to_string();
                if *self.workspace.borrow() != workspace {
                    tasks::go_to(&workspace);
                }
                started = self.start_chat_on(workspace);
                &started
            }
            // Ctrl+Enter: a new chat, in front, for a new subject.
            _ => {
                started = self.start_chat();
                &started
            }
        };
        let numbers = attached.iter().map(|a| a.number).collect();
        let key = chat.asked_with(&text, attached, "bus");
        let calls = skills::to_send(&text);
        chat.calls(key, &calls);
        // The card has gone from the other workspace already.
        if apart.is_none() {
            self.sent.borrow_mut().asked(from.clone(), &chat.id, key);
        }
        self.send(chat, key, Said::Typed(text), numbers, calls);
    }

    /// The workspace for a request that is asked apart: the next without windows where no agent works, and not
    /// this one if something was asked on it.
    fn next(&self) -> Option<i64> {
        let here = self.workspace.borrow();
        let chats = self.chats.borrow();
        let taken = chats
            .iter()
            .filter(|c| c.is_running() || (c.workspace == *here && !c.is_empty()));
        apart::next_beside(
            &taken
                .filter_map(|c| c.workspace.parse().ok())
                .collect::<Vec<_>>(),
        )
    }

    /// The person begins to say the request `utterance`: it is for the chat in front now, wherever they
    /// are once it is made out.
    pub fn speaks(&self, utterance: u32) {
        // Super+T was for skyarch: a window that opens now isn't its doing.
        if let Some(card) = self.card.borrow().as_ref() {
            card.was_ours();
        }
        let workspace = self.workspace.borrow().clone();
        let chat = self.front_on(&workspace).map(|c| c.id.clone());
        let spot = Spot { workspace, chat };
        self.spots.borrow_mut().begun(utterance, spot);
    }

    /// The person said `text`, which this `run` of the daemon keeps as `utterance`: asked as if it was
    /// typed in its chat ([`Conversation::speaks`]), with what is attached to the field of that chat where the
    /// person sees it. Else says why it isn't asked anywhere. No view steps aside for it (`sent`): who speaks may be typing in one.
    pub fn said(&self, run: Run, utterance: u32, text: &str) -> Result<(), &'static str> {
        let spot = self.spots.borrow_mut().take(utterance);
        let chat = match spot {
            Some(Spot { chat: Some(id), .. }) => match self.chat(&id) {
                Some(chat) => chat,
                None => return Err("That chat was closed, so this isn't asked"),
            },
            Some(Spot { workspace, .. }) => self
                .front_on(&workspace)
                .unwrap_or_else(|| self.start_chat_on(workspace)),
            None => self.front_chat(),
        };
        // Asked of all before any is taken: none is lost when it isn't sent.
        let ready = Cell::new(true);
        self.each_view(|view| ready.set(ready.get() & (!view.shows(&chat) || view.can_give())));
        if !ready.get() {
            return Err("What is attached can't be sent, so this isn't asked");
        }
        let attached = RefCell::new(Vec::new());
        self.each_view(|view| {
            if view.shows(&chat) {
                attached.borrow_mut().extend(view.give_attached());
            }
        });
        let attached: Vec<Attached> = attached.into_inner();
        let numbers = attached.iter().map(|a| a.number).collect();
        let key = chat.asked_with(text, attached, "voice");
        self.send(
            &chat,
            key,
            Said::Spoken(run, utterance),
            numbers,
            Vec::new(),
        );
        Ok(())
    }

    /// `calls` has the skills it calls by name.
    fn send(&self, chat: &Chat, key: u64, asked: Said, attached: Vec<u32>, calls: Vec<String>) {
        watch::ask(
            chat.id.clone(),
            chat.choice(),
            key,
            asked,
            attached,
            calls,
            self.updates.clone(),
        );
        // Its first request names the chat.
        self.refresh();
    }

    /// The card, made on first use.
    fn card(self: &Rc<Self>) -> Rc<Card> {
        if let Some(card) = self.card.borrow().as_ref() {
            return card.clone();
        }
        let actions = Actions {
            select: later(self, |c, id| c.select(id)),
            close: later(self, |c, id| c.close_chat(id)),
            new: {
                let new = later(self, |c, _| c.new_chat());
                Box::new(move || new(""))
            },
            pin: {
                let pin = later(self, |c, _| c.pin());
                Box::new(move || pin(""))
            },
            moved: Rc::new(save_place),
            uncovered: {
                let weak = Rc::downgrade(self);
                Box::new(move || {
                    if let Some(conversation) = weak.upgrade()
                        && let Some(uncovered) = conversation.uncovered.borrow().as_ref()
                    {
                        uncovered();
                    }
                })
            },
        };
        let came: Rc<dyn Fn()> = {
            let weak = Rc::downgrade(self);
            Rc::new(move || {
                let came = weak.upgrade().and_then(|c| c.came.borrow().clone());
                if let Some(came) = came {
                    came();
                }
            })
        };
        let moved = came.clone();
        let actions = Actions {
            moved: Rc::new(move |to| {
                save_place(to);
                moved();
            }),
            ..actions
        };
        let weak = Rc::downgrade(self);
        let find = move |text: &str| {
            let Some(conversation) = weak.upgrade() else {
                return Vec::new();
            };
            let apps = conversation.tasks.apps();
            search::suggest(text, &apps, &mut conversation.files.borrow_mut())
        };
        let weak = Rc::downgrade(self);
        let open = move |suggestion: &Suggestion, apart: bool| {
            if let Some(conversation) = weak.upgrade() {
                conversation.open(suggestion, apart);
            }
        };
        let quick = Quick {
            find: Box::new(find),
            open: Box::new(open),
            next: {
                let weak = Rc::downgrade(self);
                Box::new(move || weak.upgrade()?.next())
            },
        };
        let card = Card::new(
            &self.app,
            self.asker(View::Card),
            (quick, self.develops()),
            actions,
            load_place(),
        );
        card.connect_typed(self.typed_in(View::Card));
        card.connect_came(move || came());
        if let Some(goes) = self.going.borrow().clone() {
            card.going().connect(goes);
        }
        if let Some(uncover) = self.uncover.borrow().clone() {
            card.view().connect_covered(uncover);
        }
        card.show_model(&self.agent.borrow());
        card.show_usage(&self.usage.borrow());
        self.show_offer(&card);
        *self.card.borrow_mut() = Some(card.clone());
        self.show_off();
        card
    }

    /// What the card's field for programming does.
    fn develops(self: &Rc<Self>) -> Develops {
        let (starts, picks, settles) = (
            Rc::downgrade(self),
            Rc::downgrade(self),
            Rc::downgrade(self),
        );
        Develops {
            start: Box::new(move |start| match starts.upgrade() {
                Some(conversation) => conversation.develop(start),
                None => Err("The desktop is closing.".into()),
            }),
            pick: Box::new(move |from, picked| {
                if let Some(conversation) = picks.upgrade() {
                    conversation.pick_folder(from, picked);
                }
            }),
            settings: Box::new(move || {
                if let Some(conversation) = settles.upgrade() {
                    conversation.make_room();
                    tasks::open_settings("agents");
                }
            }),
            models: Box::new(|developer, told| {
                tasks::agent_models(&developer.id, developer.own, told);
            }),
        }
    }

    /// Starts the person's developer agent in a terminal, as an app: where they are, or apart. The card goes first, as for
    /// an app too, and comes back if it can't be started.
    fn develop(&self, start: &Start) -> Result<(), String> {
        let task = start
            .words()
            .map_err(|e| format!("What you pasted couldn't be kept for it: {e}."))?;
        let folder = &start.folder;
        // The others are made in the terminal, when it starts.
        if matches!(start.aim, None | Some(Aim::Skill(_) | Aim::Icons)) {
            std::fs::create_dir_all(folder)
                .map_err(|e| format!("{} couldn't be made: {e}.", folder.display()))?;
        }
        let handed = Handed {
            agent: start.developer.id.clone(),
            own: start.developer.own,
            folder: folder.clone(),
            aim: start.aim,
            skill: start.skill.clone(),
            model: start.model.clone(),
            task,
            desktop: None,
        };
        let card = self.card.borrow().clone();
        if let Some(card) = &card {
            card.leave();
        }
        let (tasks, name, apart) = (
            self.tasks.clone(),
            start.developer.name.clone(),
            start.apart,
        );
        let begin = move |handed: &Handed| -> Result<(), String> {
            let begun = handed
                .write()
                .map_err(|e| format!("The task couldn't be handed over: {e}."))
                .and_then(|at| {
                    if tasks.begin_agent(&at, &name, apart) {
                        return Ok(());
                    }
                    let _ = std::fs::remove_file(&at);
                    Err("No terminal could be opened for it.".to_owned())
                });
            if begun.is_err()
                && let Some(card) = &card
            {
                card.show();
            }
            begun
        };
        if start.desktop {
            // The daemon lets the one start use it. Where it doesn't, the terminal says so, and has the task.
            let offered = serde_json::to_string(&handed).map_err(|e| e.to_string())?;
            watch::agents_call(
                "OfferDesktop",
                offered,
                move |word: Result<String, String>| {
                    let word = word.unwrap_or_else(|e| {
                        eprintln!("skyarch-shell: a developer agent without the desktop: {e}");
                        String::new()
                    });
                    let handed = Handed {
                        desktop: Some(word),
                        ..handed
                    };
                    if let Err(e) = begin(&handed) {
                        eprintln!("skyarch-shell: {e}");
                    }
                },
            );
        } else {
            begin(&handed)?;
        }
        if start.aim.is_none()
            && let Err(e) = coding::remember(folder)
        {
            eprintln!("skyarch-shell: keeping the folder: {e}");
        }
        Ok(())
    }

    /// Has the person pick a folder in a window of its own. The card, which would lie over that and has the keyboard,
    /// is away until they have.
    fn pick_folder(&self, from: Option<&Path>, picked: Picked) {
        let Some(card) = self.card.borrow().clone() else {
            return;
        };
        let dialog = gtk::FileDialog::new();
        dialog.set_title("The folder your developer agent works in");
        dialog.set_accept_label(Some("Choose"));
        let from = from.map_or_else(glib::home_dir, Path::to_owned);
        dialog.set_initial_folder(Some(&gio::File::for_path(from)));
        card.leave();
        dialog.select_folder(
            None::<&gtk::Window>,
            gio::Cancellable::NONE,
            move |chosen| {
                card.show();
                card.view().set_develops(true);
                picked(chosen.ok().and_then(|folder| folder.path()));
            },
        );
    }

    /// Opens a suggestion the person chose, and hides the card: the app, settings page, file or
    /// folder comes up where they are, or `apart` on the next free workspace.
    fn open(self: &Rc<Self>, suggestion: &Suggestion, apart: bool) {
        if let Target::Written = suggestion.target {
            return self.develop_for(Aim::Skill(SkillKind::Workflow));
        }
        // At once: while it fades it has the keyboard, and Hyprland gives a new window none.
        if let Some(card) = self.card.borrow().as_ref() {
            card.leave();
        }
        match &suggestion.target {
            Target::App(app) => {
                self.tasks.launch(app, apart);
            }
            Target::File { path, folder } => self.tasks.open_file(path, *folder, apart),
            Target::Page(page) => tasks::open_settings(page),
            // The field has it.
            Target::Skill(_) | Target::Written => {}
        }
    }

    /// What the view `from` calls to ask.
    fn asker(self: &Rc<Self>, from: View) -> Ask {
        let weak = Rc::downgrade(self);
        Box::new(move |chat, text, attached, goes| {
            if let Some(conversation) = weak.upgrade() {
                conversation.ask(&from, chat, text, attached, goes);
            }
        })
    }

    /// What `view` calls when something is typed in it.
    fn typed_in(self: &Rc<Self>, view: View) -> impl Fn() + 'static {
        let weak = Rc::downgrade(self);
        move || {
            if let Some(conversation) = weak.upgrade() {
                conversation.sent.borrow_mut().goes_on(&view);
            }
        }
    }

    /// Shows the workspace's chats in the card, if it was made.
    fn refresh(&self) {
        self.tell_front(false);
        let Some(card) = self.card.borrow().clone() else {
            return;
        };
        let front = self.front_chat();
        self.unread.borrow_mut().remove(&front.id);
        let pinned: Vec<String> = self
            .pinned
            .borrow()
            .iter()
            .map(|p| p.chat_id().to_owned())
            .collect();
        let unread = self.unread.borrow();
        card.show_chats(&self.workspace_chats(), &front, &|id| Told {
            pinned: pinned.iter().any(|p| p == id),
            unread: unread.get(id).copied(),
        });
    }

    /// Tells the daemon which chat is in front, so that what it says of another begins with which one that
    /// is; if it changed, or `again`.
    pub fn tell_front(&self, again: bool) {
        let front = self.front_on(&self.workspace.borrow());
        let front = front.map(|c| c.id.clone()).unwrap_or_default();
        if again || self.told_front.borrow().as_ref() != Some(&front) {
            *self.told_front.borrow_mut() = Some(front.clone());
            watch::chat_in_front(front);
        }
    }

    fn workspace_chats(&self) -> Vec<Rc<Chat>> {
        let workspace = self.workspace.borrow();
        self.chats
            .borrow()
            .iter()
            .filter(|c| c.workspace == *workspace)
            .cloned()
            .collect()
    }

    /// The chat in front on the workspace you're on, started if there is none.
    fn front_chat(&self) -> Rc<Chat> {
        let workspace = self.workspace.borrow().clone();
        self.front_on(&workspace)
            .unwrap_or_else(|| self.start_chat_on(workspace))
    }

    /// The chat in front on `workspace`, if it has any.
    fn front_on(&self, workspace: &str) -> Option<Rc<Chat>> {
        let front = self.front.borrow().get(workspace).cloned();
        if let Some(chat) = front.and_then(|id| self.chat(&id)) {
            return Some(chat);
        }
        let chats = self.chats.borrow();
        let last = chats.iter().rfind(|c| c.workspace == workspace)?;
        self.front
            .borrow_mut()
            .insert(workspace.to_owned(), last.id.clone());
        Some(last.clone())
    }

    /// Starts a chat on the workspace you're on, in front.
    fn start_chat(&self) -> Rc<Chat> {
        let workspace = self.workspace.borrow().clone();
        self.start_chat_on(workspace)
    }

    fn start_chat_on(&self, workspace: String) -> Rc<Chat> {
        let number = self.next.get();
        self.next.set(number + 1);
        // Unique across runs of the shell: the daemon keeps context by this name.
        let id = format!("{}-{number}", std::process::id());
        let chat = Chat::new(id.clone(), workspace.clone());
        let updates = self.updates.clone();
        chat.connect_acts(move |chat, key, act| messages::act(chat, key, act, &updates));
        self.chats.borrow_mut().push(chat.clone());
        self.front.borrow_mut().insert(workspace, id);
        chat
    }

    fn new_chat(&self) {
        // An empty chat in front is new enough.
        if !self.front_chat().is_empty() {
            self.start_chat();
        }
        self.refresh();
        if let Some(card) = self.card.borrow().as_ref() {
            card.show();
        }
    }

    fn select(&self, id: &str) {
        let workspace = self.workspace.borrow().clone();
        self.front.borrow_mut().insert(workspace, id.to_owned());
        self.refresh();
    }

    fn close_chat(&self, id: &str) {
        self.unpin(id);
        if self
            .chat(id)
            .is_some_and(|chat| chat.has_waiting() || chat.has_attached())
        {
            watch::forget(id.to_owned());
        }
        self.chats.borrow_mut().retain(|c| c.id != id);
        self.front.borrow_mut().retain(|_, front| front != id);
        self.unseen.borrow_mut().remove(id);
        self.unread.borrow_mut().remove(id);
        watch::voice_call("ChatClosed", (id.to_owned(),));
        self.show_what_runs(None);
        self.refresh();
        self.update_marks();
    }

    /// Opens the chat in front as a window that stays, or brings its window forward.
    fn pin(self: &Rc<Self>) {
        let chat = self.front_chat();
        if let Some(card) = self.card.borrow().as_ref() {
            card.hide();
        }
        if let Some(window) = self.pinned.borrow().iter().find(|p| p.chat_id() == chat.id) {
            window.present();
            return;
        }
        let unpin = {
            let unpin = later(self, |c, id| c.unpin(id));
            let id = chat.id.clone();
            Rc::new(move || unpin(&id)) as Rc<dyn Fn()>
        };
        let view = View::Pinned(chat.id.clone());
        let window = Pinned::new(&self.app, &chat, self.asker(view.clone()), unpin);
        window.connect_typed(self.typed_in(view));
        if let Some(uncover) = self.uncover.borrow().clone() {
            window.view().connect_covered(uncover);
        }
        window.show_model(&self.agent.borrow());
        window.show_usage(&self.usage.borrow());
        self.pinned.borrow_mut().push(window);
        self.refresh();
    }

    fn unpin(&self, id: &str) {
        let at = self.pinned.borrow().iter().position(|p| p.chat_id() == id);
        if let Some(at) = at {
            let window = self.pinned.borrow_mut().remove(at);
            window.close();
            self.refresh();
        }
    }

    fn chat(&self, id: &str) -> Option<Rc<Chat>> {
        self.chats.borrow().iter().find(|c| c.id == id).cloned()
    }

    fn by_request(&self, id: Id) -> Option<Rc<Chat>> {
        asked_in(&self.chats.borrow(), id)
    }

    /// Request `id` of `chat` came on: the progress sheet says so if it's the one shown there.
    fn show_progress(&self, chat: &Chat, id: Id) {
        let shown = self.runs_here();
        if let Some((of, exchange)) = shown
            && !self.aside.get()
            && of.id == chat.id
            && exchange.id == Some(id)
        {
            self.progress.show(&exchange, &self.agent.borrow());
        }
    }

    /// The request that runs on the workspace the person is on, with its chat.
    fn runs_here(&self) -> Option<(Rc<Chat>, Exchange)> {
        let (chats, workspace) = (self.chats.borrow(), self.workspace.borrow());
        self.running.borrow_mut().shown(&chats, &workspace)
    }

    /// Has the progress sheet show the request that runs here, or when none does, for a moment the one
    /// that `ended`, if it's given.
    fn show_what_runs(&self, ended: Option<&Exchange>) {
        let shown = self.runs_here();
        let shown = shown.as_ref().map(|(_, exchange)| exchange).or(ended);
        match shown.filter(|_| !self.aside.get()) {
            Some(exchange) => self.progress.show(exchange, &self.agent.borrow()),
            None => self.progress.hide(),
        }
    }

    /// Request `id` of `chat` is over: its chat comes back if it ends with words for the person
    /// who asked in it, and they're still on its workspace. If they are in another chat in the card, that
    /// one stays in front, or what they type would be sent to this one: its tab says that it ended.
    fn finished(self: &Rc<Self>, chat: &Rc<Chat>, id: Id) {
        let Some(exchange) = chat.exchange(id) else {
            return;
        };
        let words = exchange.answer.is_some() || exchange.state == State::Failed;
        let here = chat.workspace == *self.workspace.borrow();
        let person = matches!(exchange.actor.as_str(), "bus" | "voice");
        if !person || !words || !here {
            self.show_what_runs(here.then_some(&exchange));
            return;
        }
        self.show_what_runs(None);
        if let Some(window) = self.pinned.borrow().iter().find(|p| p.chat_id() == chat.id) {
            window.present();
            return;
        }
        let in_card = (self.card.borrow().as_ref()).is_some_and(|card| card.is_shown());
        if in_card && self.front_chat().id != chat.id {
            let failed = exchange.state == State::Failed;
            self.unread.borrow_mut().insert(chat.id.clone(), failed);
            self.refresh();
            return;
        }
        let workspace = self.workspace.borrow().clone();
        self.front.borrow_mut().insert(workspace, chat.id.clone());
        if exchange.actor == "voice" {
            // Who only speaks may never have opened it.
            self.card();
        }
        self.refresh();
        if self.aside.get() {
            self.answered_beneath.set(true);
            return;
        }
        let card = self.card.borrow().clone();
        if let Some(card) = card {
            let failed = exchange.state == State::Failed;
            self.brings(&card, chat.id.clone(), failed);
        }
    }

    /// Has the card come up for the end of chat `id`, which is in front, or wait while it would hide the
    /// window for the password, or what is drawn on.
    fn brings(&self, card: &Rc<Card>, id: String, failed: bool) {
        if !asks_first() || card.is_shown() {
            return card.show();
        }
        let waited = self.later.replace(Some((id.clone(), failed)));
        // One card for both, with the later one in front: the tab of the other says that it ended.
        if let Some((id, failed)) = waited.filter(|(other, _)| *other != id) {
            self.marks_ended(id, failed);
        }
    }

    /// The request sent `from` there was taken up: the card hides, and a pinned window that still has the
    /// focus gives it back to the window that had it before.
    fn step_aside(&self, from: &View) {
        match from {
            View::Card => {
                if let Some(card) = self.card.borrow().as_ref()
                    && card.is_shown()
                {
                    card.step_aside();
                }
            }
            View::Pinned(chat) => {
                let pinned = self.pinned.borrow();
                if pinned.iter().any(|p| p.chat_id() == chat && p.is_active()) {
                    focus_previous_window();
                }
            }
        }
    }
}

/// Whether the person is typing the password, or draws an area for a picture, or the picture is being taken:
/// nothing comes up over that.
fn asks_first() -> bool {
    password::is_up() || picture::is_veiled() || picture::is_taken()
}

/// A request that waits for the person, and the workspace of its chat, where they are known.
type Waiting = (Option<Id>, String);

/// Each workspace's mark: the greatest of its chats'. A chat waits while one of those `waiting`, for an
/// approval or an answer, is a request of its own, works while a request of it runs, and is otherwise
/// marked as its last request ended if that is in `unseen`. One of a chat not known here (the shell
/// started after it) marks its workspace too.
fn marks(chats: &[Rc<Chat>], waiting: &[Waiting], unseen: &HashMap<String, bool>) -> Marks {
    let of = |chat: &Chat, (id, _): &Waiting| id.is_some_and(|id| chat.has(id));
    let mut marks: Marks = waiting
        .iter()
        .filter(|(_, workspace)| !workspace.is_empty())
        .filter(|one| !chats.iter().any(|chat| of(chat, one)))
        .map(|(_, workspace)| (workspace.clone(), Mark::Waiting))
        .collect();
    let waits = |chat: &Chat| waiting.iter().any(|one| of(chat, one));
    for chat in chats {
        let mark = if waits(chat) {
            Mark::Waiting
        } else if chat.is_running() {
            Mark::Working
        } else {
            match unseen.get(&chat.id) {
                Some(true) => Mark::Failed,
                Some(false) => Mark::Done,
                None => continue,
            }
        };
        marks
            .entry(chat.workspace.clone())
            .and_modify(|m| *m = (*m).max(mark))
            .or_insert(mark);
    }
    marks
}

/// The chat of `chats` that request `id` is of.
fn asked_in(chats: &[Rc<Chat>], id: Id) -> Option<Rc<Chat>> {
    chats.iter().find(|c| c.has(id)).cloned()
}

/// The chat of `chats` that asked `text`, which `actor` did, and doesn't know its number yet.
fn waiting_for(chats: &[Rc<Chat>], text: &str, actor: &str) -> Option<Rc<Chat>> {
    let of = |state| chats.iter().find(|c| c.waits_for(text, actor, state));
    of(State::Waiting).or_else(|| of(State::Declined)).cloned()
}

/// A callback for a surface's button that acts once GTK is done with the click, since acting
/// may remove the button (a tab) or its window.
fn later(conversation: &Rc<Conversation>, act: fn(&Rc<Conversation>, &str)) -> Box<dyn Fn(&str)> {
    let weak: Weak<Conversation> = Rc::downgrade(conversation);
    Box::new(move |id: &str| {
        let weak = weak.clone();
        let id = id.to_owned();
        glib::idle_add_local_once(move || {
            if let Some(conversation) = weak.upgrade() {
                act(&conversation, &id);
            }
        });
    })
}

/// Focuses the window that had the focus before the one that has it (a pinned chat's), but for those the
/// person has hidden.
fn focus_previous_window() {
    let Ok(hyprland) = Instance::find() else {
        return;
    };
    let Ok(windows) = hyprland.windows() else {
        return;
    };
    let before = |w: &&skyarch_hypr::Window| w.focus_history_id > 0 && !w.workspace.is_away();
    let previous = windows.iter().filter(before);
    if let Some(previous) = previous.min_by_key(|w| w.focus_history_id) {
        focus_window(&hyprland, &previous.address);
    }
}

fn focus_window(hyprland: &Instance, window: &Address) {
    let _ = hyprland.dispatch(&format!(
        "hl.dsp.focus({{ window = {} }})",
        lua_string(&format!("address:{window}"))
    ));
}

fn settings_file() -> Option<PathBuf> {
    Some(glib::user_config_dir().join("skyarch/shell"))
}

/// The settings file as it is (empty if there is none).
fn settings() -> glib::KeyFile {
    let file = glib::KeyFile::new();
    if let Some(path) = settings_file() {
        let _ = file.load_from_file(&path, glib::KeyFileFlags::KEEP_COMMENTS);
    }
    file
}

/// Changes the settings file; other groups and keys stay as they are.
fn save(change: impl FnOnce(&glib::KeyFile)) {
    let Some(path) = settings_file() else { return };
    let file = settings();
    change(&file);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = file.save_to_file(&path) {
        eprintln!("skyarch-shell: saving {}: {e}", path.display());
    }
}

/// Where the card was left: its left and bottom margins.
fn load_place() -> Option<(i32, i32)> {
    match settings().integer_list(GROUP, PLACE).ok()?.as_slice() {
        [left, bottom] => Some((*left, *bottom)),
        _ => None,
    }
}

fn save_place((left, bottom): (i32, i32)) {
    // A key file list (glib-rs has no setter for integer lists).
    save(|file| {
        file.set_string(GROUP, PLACE, &format!("{left};{bottom}"));
        // What this replaced: the layouts (panel, floating, window), and the top left corner.
        let _ = file.remove_key(GROUP, "Mode");
        let _ = file.remove_key(GROUP, "Position");
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::{later, nth};
    use gtk::gio;

    #[test]
    fn a_spoken_request_is_for_the_chat_it_was_begun_in_even_after_the_daemon_restarts() {
        let spot = |chat: &str| Spot {
            workspace: "1".into(),
            chat: Some(chat.into()),
        };
        let mut spots = Spots::default();
        for (utterance, chat) in [(1, "mail"), (2, "music"), (3, "notes")] {
            spots.begun(utterance, spot(chat));
        }
        assert_eq!(spots.take(2), Some(spot("music")));
        assert_eq!(spots.take(2), None);
        // A new daemon: its first request isn't the old one's.
        spots.begun(1, spot("code"));
        assert_eq!(spots.take(1), Some(spot("code")));
        assert_eq!(spots.take(3), None);
        for utterance in 2..40 {
            spots.begun(utterance, spot("mail"));
        }
        assert_eq!(spots.0.len(), SPOKEN);
    }

    /// A chat on `workspace` with request `id` asked, and started unless `queued`.
    fn chat(name: &str, workspace: &str, id: u32) -> Rc<Chat> {
        let chat = Chat::new(name.into(), workspace.into());
        let key = chat.asked("open firefox");
        chat.sent(key, nth(id));
        chat.started(nth(id), "open firefox", "bus");
        chat
    }

    /// An approval of `request`, asked on `workspace`.
    fn waiting(request: u32, workspace: &str) -> Waiting {
        (Some(nth(request)), workspace.into())
    }

    #[test]
    fn a_workspace_shows_its_most_pressing_chat() {
        let one = chat("a", "1", 1);
        let two = chat("b", "2", 2);
        let three = chat("c", "2", 3);
        let chats = [one.clone(), two.clone(), three.clone()];
        let none = HashMap::new();
        let shown = marks(&chats, &[], &none);
        assert_eq!(shown["1"], Mark::Working);
        assert_eq!(shown["2"], Mark::Working);
        // Request 3 waits for approval: its workspace says so, whatever the other chat does.
        let shown = marks(&chats, &[waiting(3, "2")], &none);
        assert_eq!((shown["1"], shown["2"]), (Mark::Working, Mark::Waiting));
        // Two wait at once: both are, until each is answered.
        let shown = marks(&chats, &[waiting(3, "2"), waiting(1, "1")], &none);
        assert_eq!((shown["1"], shown["2"]), (Mark::Waiting, Mark::Waiting));
        // One of a chat this shell doesn't know.
        let shown = marks(&chats, &[waiting(9, "7")], &none);
        assert_eq!((shown["7"], shown["2"]), (Mark::Waiting, Mark::Working));
        // Ended and seen: no mark.
        one.finished(nth(1), true, "{}");
        assert!(!marks(&chats, &[], &none).contains_key("1"));
        // Ended unseen: unread, or an error, which a working chat doesn't hide.
        let unseen = HashMap::from([("a".to_owned(), false), ("b".to_owned(), true)]);
        two.finished(nth(2), false, "no model");
        let shown = marks(&chats, &[], &unseen);
        assert_eq!(shown["1"], Mark::Done);
        assert_eq!(shown["2"], Mark::Failed);
        // A chat asked again works, whatever its last request did.
        three.finished(nth(3), true, "{}");
        let again = two.asked("try again");
        two.sent(again, nth(4));
        assert_eq!(marks(&chats, &[], &unseen)["2"], Mark::Working);
        // Declined: the person's own answer leaves no mark.
        two.declined(nth(4), "you declined: Press Enter on kitty");
        assert!(!marks(&chats, &[], &none).contains_key("2"));
    }

    /// What the person types in the card stays there, whoever asks something meanwhile. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn only_a_request_sent_from_the_card_hides_it() {
        use gtk::prelude::ApplicationExt;

        let _theme = crate::usage::gallery::start();
        let app = Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
        app.register(gio::Cancellable::NONE).expect("an app");
        let (updates, _told) = async_channel::unbounded();
        let conversation = Conversation::new(&app, updates, Tasks::new());
        conversation.toggle();
        skyarch_ui::picture::wait(400);
        let card = conversation.card();
        let started = |id, text: &str, actor: &str| {
            conversation.request(&Request::Started {
                id: nth(id),
                text: text.into(),
                actor: actor.into(),
            });
            skyarch_ui::picture::wait(400);
            card.is_shown()
        };
        // From a terminal, by a skill's timer (`skyarch ask --skill`), and from another program.
        let elsewhere = [
            ("open kitty", "cli"),
            ("good morning", "cli"),
            ("type hello", "bus"),
            // Also what is spoken: they may be typing here.
            ("close the tab", "voice"),
        ];
        let mut id = 0;
        for draft in ["", "a letter to"] {
            card.type_in(draft);
            for (text, actor) in elsewhere {
                id += 1;
                assert!(started(id, text, actor), "{text}, over {draft:?}");
                assert_eq!(card.typed(), draft);
            }
        }
        // Sent from the card, without asking the daemon.
        let send = |text| {
            card.type_in("");
            let chat = conversation.front_chat();
            let key = chat.asked(text);
            let mut sent = conversation.sent.borrow_mut();
            sent.asked(View::Card, &chat.id, key);
        };
        send("open firefox");
        assert!(started(20, "open kitty", "cli"), "another comes first");
        assert!(!started(21, "open firefox", "bus"), "it was sent from here");
        conversation.toggle();
        skyarch_ui::picture::wait(400);
        // The next is being typed already.
        send("open files");
        card.type_in("and");
        assert!(started(22, "open files", "bus"));
        // Opened anew before it is taken up.
        card.type_in("");
        send("open mail");
        conversation.toggle();
        skyarch_ui::picture::wait(400);
        conversation.toggle();
        assert!(started(23, "open mail", "bus"));
    }

    /// What the person types while the card steps aside brings it back, and nothing does once they hid it
    /// or turned to something else. Needs a display, under Hyprland.
    #[test]
    #[ignore = "needs a display"]
    fn typing_brings_back_only_a_card_that_steps_aside() {
        use gtk::prelude::ApplicationExt;

        let _theme = crate::usage::gallery::start();
        let app = Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
        app.register(gio::Cancellable::NONE).expect("an app");
        let (updates, _told) = async_channel::unbounded();
        let conversation = Conversation::new(&app, updates, Tasks::new());
        let card = conversation.card();
        let wait = skyarch_ui::picture::wait;
        let settings = gtk::Settings::default().expect("a display");
        let open = || {
            card.type_in("");
            card.show();
            wait(400);
            assert!(card.is_shown());
            // Before that a click doesn't tell whether it counts as on the card.
            for _ in 0..60 {
                if card.on_screen().is_some() {
                    return;
                }
                wait(50);
            }
            panic!("Hyprland doesn't have the card on the screen");
        };
        // Without animations it is as long about it.
        for animated in [true, false] {
            settings.set_gtk_enable_animations(animated);
            for into in [0, 40] {
                open();
                conversation.step_aside(&View::Card);
                wait(into);
                assert!(!card.is_shown());
                card.type_in("a");
                assert!(
                    card.is_shown(),
                    "typed {into} ms into the fade, animated: {animated}"
                );
                wait(400);
                assert!(card.is_shown(), "the fade's end doesn't hide it");
                assert_eq!(card.typed(), "a");
            }
            type Way = fn(&Rc<Conversation>);
            let ways: [(&str, Way); 6] = [
                ("Escape", |c| c.card().hide()),
                ("a click outside", |c| {
                    c.elsewhere(&Elsewhere::Pressed(-9000.0, -9000.0));
                    c.elsewhere(&Elsewhere::LetGo);
                }),
                ("a shortcut", |c| c.elsewhere(&Elsewhere::Focus)),
                ("another workspace", |c| c.elsewhere(&Elsewhere::Workspace)),
                ("another surface", |c| c.make_room()),
                ("Super+Space", |c| c.toggle()),
            ];
            for (way, close) in ways {
                // Also while it steps aside; Super+Space opens it anew then.
                for aside in [false, true] {
                    if aside && way == "Super+Space" {
                        continue;
                    }
                    open();
                    if aside {
                        conversation.step_aside(&View::Card);
                    }
                    close(&conversation);
                    card.type_in("b");
                    assert!(
                        !card.is_shown(),
                        "{way}, stepping aside: {aside}, animated: {animated}"
                    );
                    wait(400);
                    assert!(
                        !card.is_shown(),
                        "{way}, stepping aside: {aside}, animated: {animated}"
                    );
                }
            }
            open();
            let on = card.on_screen().expect("on the screen");
            let (x, y) = (on.x + on.width / 2.0, on.y + on.height / 2.0);
            conversation.elsewhere(&Elsewhere::Pressed(x, y));
            conversation.elsewhere(&Elsewhere::LetGo);
            assert!(card.is_shown(), "a click on it, animated: {animated}");
            card.hide();
            wait(400);
            // Opened, and clicked elsewhere before Hyprland has it on the screen.
            card.show();
            assert_eq!(card.on_screen(), None);
            conversation.elsewhere(&Elsewhere::Pressed(-9000.0, -9000.0));
            conversation.elsewhere(&Elsewhere::LetGo);
            card.type_in("b");
            assert!(!card.is_shown(), "a click at once, animated: {animated}");
            wait(400);
            assert!(!card.is_shown(), "a click at once, animated: {animated}");
            // It has gone: what is typed then goes elsewhere.
            open();
            conversation.step_aside(&View::Card);
            wait(400);
            card.type_in("c");
            wait(400);
            assert!(!card.is_shown());
        }
    }

    /// An answer in another chat doesn't come before the one the person is in: what they type is for that.
    /// Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn an_answer_leaves_the_chat_the_person_is_in() {
        use gtk::prelude::ApplicationExt;

        let _theme = crate::usage::gallery::start();
        let app = Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
        app.register(gio::Cancellable::NONE).expect("an app");
        let (updates, _told) = async_channel::unbounded();
        let conversation = Conversation::new(&app, updates, Tasks::new());
        let card = conversation.card();
        let wait = skyarch_ui::picture::wait;
        let ask = |id| {
            let chat = conversation.start_chat();
            let key = chat.asked("what is this");
            chat.sent(key, nth(id));
            chat.started(nth(id), "what is this", "bus");
            chat
        };
        let ends = |id, ok| {
            if ok {
                conversation.request(&Request::Step {
                    id: nth(id),
                    step: serde_json::json!({ "answer": "A cat." }),
                });
            }
            conversation.request(&Request::Finished {
                id: nth(id),
                ok,
                declined: false,
                result: "no model".into(),
            });
            wait(400);
        };
        let [one, two, three] = [1, 2, 3].map(ask);
        let mine = conversation.start_chat();
        card.show();
        wait(400);
        card.type_in("and");
        ends(1, true);
        ends(2, false);
        assert_eq!(conversation.front_chat().id, mine.id);
        assert_eq!(card.typed(), "and");
        let unread = HashMap::from([(one.id.clone(), false), (two.id.clone(), true)]);
        assert_eq!(*conversation.unread.borrow(), unread);
        conversation.select(&one.id);
        conversation.close_chat(&two.id);
        assert!(conversation.unread.borrow().is_empty(), "seen, and gone");
        // Hidden, the card comes back with the chat that ended.
        card.hide();
        wait(400);
        ends(3, true);
        assert!(card.is_shown());
        assert_eq!(conversation.front_chat().id, three.id);
        assert!(conversation.unread.borrow().is_empty());
    }

    /// Two answers that waited for the password: the card comes up once, with the later one, and the other's
    /// tab tells of it. Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn answers_that_waited_are_all_told_of_once() {
        use gtk::prelude::ApplicationExt;

        let _theme = crate::usage::gallery::start();
        let app = Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
        app.register(gio::Cancellable::NONE).expect("an app");
        let (updates, _told) = async_channel::unbounded();
        let conversation = Conversation::new(&app, updates, Tasks::new());
        let card = conversation.card();
        let wait = skyarch_ui::picture::wait;
        let ends = |id, ok| {
            let chat = conversation.start_chat();
            let key = chat.asked("what is this");
            chat.sent(key, nth(id));
            chat.started(nth(id), "what is this", "bus");
            conversation.request(&Request::Finished {
                id: nth(id),
                ok,
                declined: false,
                result: "no model".into(),
            });
            wait(400);
            chat
        };
        let taken = picture::tests::taken;
        taken(true);
        let one = ends(1, false);
        let two = ends(2, false);
        assert!(!card.is_shown());
        taken(false);
        conversation.keyboard_changed();
        wait(400);
        assert!(card.is_shown());
        assert_eq!(conversation.front_chat().id, two.id);
        let unread = HashMap::from([(one.id.clone(), true)]);
        assert_eq!(*conversation.unread.borrow(), unread);

        // One that the person looked at meanwhile doesn't come up again.
        conversation.toggle();
        wait(400);
        taken(true);
        ends(3, false);
        conversation.toggle();
        wait(400);
        assert!(card.is_shown());
        conversation.toggle();
        wait(400);
        taken(false);
        conversation.keyboard_changed();
        wait(400);
        assert!(!card.is_shown());
    }

    /// Which request makes a view step aside: only the exchange sent from there.
    #[test]
    fn a_request_from_elsewhere_steps_nobody_aside() {
        let chat = Chat::new("a".into(), "1".into());
        let chats = [chat.clone()];
        let mut sent = Sent::default();
        // As the conversation does when the daemon takes a request up.
        let taken_up = |sent: &mut Sent, id, text, actor| {
            let chat = waiting_for(&chats, text, actor).unwrap_or_else(|| chats[0].clone());
            chat.started(nth(id), text, actor);
            sent.taken_up(&chat.id, chat.exchange(nth(id)).unwrap().key)
        };
        // A terminal's, and a skill's timer's, which runs `skyarch ask --skill`.
        assert_eq!(taken_up(&mut sent, 1, "open kitty", "cli"), None);
        assert_eq!(taken_up(&mut sent, 2, "good morning", "cli"), None);
        let key = chat.asked("open firefox");
        sent.asked(View::Card, &chat.id, key);
        // Spoken in the same chat, with the same words.
        chat.asked_with("open firefox", Vec::new(), "voice");
        assert_eq!(taken_up(&mut sent, 7, "open firefox", "voice"), None);
        // They come while the card's own waits for its turn, one with the same words.
        assert_eq!(taken_up(&mut sent, 3, "good morning", "cli"), None);
        assert_eq!(taken_up(&mut sent, 4, "open firefox", "cli"), None);
        assert_eq!(
            taken_up(&mut sent, 5, "open firefox", "bus"),
            Some(View::Card)
        );
        assert_eq!(taken_up(&mut sent, 6, "open firefox", "bus"), None);
    }

    /// The daemon was started again and counts from 1 once more: each answer goes under its own
    /// question, whatever number both have.
    #[test]
    fn a_later_runs_numbers_are_other_requests() {
        let finished = chat("a", "1", 1);
        finished.step(nth(1), &serde_json::json!({ "answer": "5" }));
        finished.finished(nth(1), true, "{}");
        let running = chat("b", "1", 2);
        let gone = Some(nth(1).run);
        assert!(!finished.gone(gone));
        assert!(running.gone(gone));

        // Asked in a new chat, and started before its number came back.
        let new = Chat::new("c".into(), "1".into());
        let key = new.asked("name the capital of france");
        let chats = [finished.clone(), running.clone(), new.clone()];
        assert!(asked_in(&chats, later(1)).is_none());
        // The same words from a terminal are another request.
        assert!(waiting_for(&chats, "name the capital of france", "cli").is_none());
        let asked_it = waiting_for(&chats, "name the capital of france", "bus").unwrap();
        assert_eq!(asked_it.id, new.id);
        new.started(later(1), "name the capital of france", "bus");
        new.sent(key, later(1));
        // Asked in the same chat, and from a terminal.
        let again = finished.asked("and half of that?");
        finished.sent(again, later(2));
        finished.started(later(2), "and half of that?", "bus");
        new.started(later(3), "open kitty", "cli");
        let of = |id| asked_in(&chats, id).map(|c| c.id.clone());
        assert_eq!(of(nth(1)).as_deref(), Some("a"));
        assert_eq!(of(nth(2)).as_deref(), Some("b"));
        assert_eq!(of(later(1)).as_deref(), Some("c"));
        assert_eq!(of(later(2)).as_deref(), Some("a"));
        assert_eq!(of(later(3)).as_deref(), Some("c"));

        for (id, answer) in [(1, "Paris."), (2, "2.5"), (3, "It's open.")] {
            let chat = asked_in(&chats, later(id)).unwrap();
            chat.step(later(id), &serde_json::json!({ "answer": answer }));
            chat.finished(later(id), true, "{}");
        }
        let said = |chat: &Chat| -> Vec<(String, State, Option<String>)> {
            let exchanges = chat.exchanges();
            let each = exchanges
                .iter()
                .map(|e| (e.text.clone(), e.state, e.answer.clone()));
            each.collect()
        };
        let done = |text: &str, answer: &str| (text.into(), State::Done, Some(answer.into()));
        assert_eq!(
            said(&finished),
            [done("open firefox", "5"), done("and half of that?", "2.5")]
        );
        assert_eq!(
            said(&new),
            [
                done("name the capital of france", "Paris."),
                done("open kitty", "It's open.")
            ]
        );
        assert_eq!(
            said(&running),
            [("open firefox".into(), State::Declined, None)]
        );
        assert_eq!(
            running.exchange(nth(2)).unwrap().steps[0].text,
            "Stopped, as the agent was no longer running"
        );
    }
}
