//! The page *Staying in charge*: the lesson on approvals and the kill switch
//! (`skyarch_setup::lesson`), done with the real card, the real keys and the real service.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Align, Orientation, glib};
use skyarch_setup::lesson::{Answer, Around, Lesson, Obstacle, Service, Step};
use skyarch_setup::system;
use skyarch_ui::{self as ui, Tone, Variant};

use super::frame::{page, shortcut_keys};
use crate::later::{Say, later};
use crate::start;
use crate::watch::Agent;

/// How often to look whether downloads and installs still run, while the page is seen.
const LOOK: Duration = Duration::from_secs(1);

pub struct Safety {
    root: gtk::Box,
    /// What there is to do now, made again at each step.
    now: gtk::Box,
    lesson: RefCell<Lesson>,
    around: RefCell<Around>,
    /// The person asked for a card, or the lesson goes on by itself: none comes up unasked.
    asked: Cell<bool>,
    /// The number of the card that is up, for when the page is left.
    card: Rc<Cell<Option<u32>>>,
    say: Say,
    busy: Box<dyn Fn() -> bool>,
    learned: RefCell<Option<Box<dyn Fn()>>>,
}

impl Safety {
    /// `busy` says whether the daemon has something to finish, which the kill switch would stop.
    pub fn new(say: &Say, busy: impl Fn() -> bool + 'static) -> Rc<Safety> {
        let root = page(
            "Staying in charge",
            "skyarch asks before it does something that matters, and one key press stops it. Try \
             both once: nothing here is real, but the keys are.",
        );
        let now = gtk::Box::new(Orientation::Vertical, 12);
        root.append(&now);
        let safety = Rc::new(Safety {
            root,
            now,
            lesson: RefCell::new(Lesson::default()),
            around: RefCell::new(Around {
                // Told in a moment; until then nothing is wrong.
                agent: true,
                service: Service::Running,
                ..Around::default()
            }),
            asked: Cell::default(),
            card: Rc::default(),
            say: say.clone(),
            busy: Box::new(busy),
            learned: RefCell::default(),
        });
        *safety.lesson.borrow_mut() = Lesson::new(safety.around.borrow().clone());
        safety.follow();
        safety.draw();
        safety
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Calls `act` when the lesson is over.
    pub fn connect_learned(&self, act: impl Fn() + 'static) {
        *self.learned.borrow_mut() = Some(Box::new(act));
    }

    /// Whether the agent is stopped because the lesson asked for it, and not by a real stop.
    pub fn has_stopped_it(&self) -> bool {
        self.lesson.borrow().step() == Step::Start
    }

    fn follow(self: &Rc<Self>) {
        // With the page, whether by another one or by closing the window, its card goes too.
        let card = self.card.clone();
        self.root.connect_unmap(move |_| {
            if let Some(id) = card.take() {
                take_away(id);
            }
        });
        // Back on it: how things are now, before the person does what it says.
        let this = Rc::downgrade(self);
        self.root.connect_map(move |_| {
            let this = this.clone();
            glib::idle_add_local_once(move || {
                if let Some(this) = this.upgrade() {
                    this.update();
                }
            });
        });
        let service = system::follow_daemon();
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(service) = service.recv().await {
                let Some(this) = this.upgrade() else { return };
                this.around.borrow_mut().service = service;
                this.update();
            }
        });
        let answers = system::follow_practice();
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok((id, answer)) = answers.recv().await {
                let Some(this) = this.upgrade() else { return };
                // After a card nobody answered, the next waits to be asked for.
                if this.lesson.borrow().card() == Some(id) {
                    this.asked.set(answer != Answer::Over);
                }
                this.lesson.borrow_mut().answered(id, answer);
                this.keep_card();
                this.draw();
                this.update();
            }
        });
        let this = Rc::downgrade(self);
        glib::timeout_add_local(LOOK, move || {
            let Some(this) = this.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if this.is_seen() {
                this.update();
            }
            glib::ControlFlow::Continue
        });
    }

    fn keep_card(&self) {
        self.card.set(self.lesson.borrow().card());
    }

    fn is_seen(&self) -> bool {
        let window = self.root.root().and_downcast::<gtk::Window>();
        self.root.is_mapped() && window.is_some_and(|window| !window.is_suspended())
    }

    /// Whether the page is seen and the keyboard is in its window. The keys of the emergency stop leave it
    /// there: Hyprland takes them, and no other surface gets the keyboard.
    fn is_used(&self) -> bool {
        let window = self.root.root().and_downcast::<gtk::Window>();
        self.is_seen() && window.is_some_and(|window| window.is_active())
    }

    pub fn show_agent(self: &Rc<Self>, agent: &Agent) {
        {
            let mut around = self.around.borrow_mut();
            around.agent = agent.running;
            around.approvals = agent.approvals.iter().any(|a| !a.practice);
            around.working = agent.is_at_work();
        }
        self.update();
    }

    /// Takes in how things are, and asks for a card where the lesson wants one.
    fn update(self: &Rc<Self>) {
        self.around.borrow_mut().busy = (self.busy)();
        let around = self.around.borrow().clone();
        let before = self.lesson.borrow().clone();
        self.lesson.borrow_mut().show(around, self.is_used());
        let wants = self.asked.get() && self.lesson.borrow_mut().wants_card(self.is_seen());
        if wants {
            let this = Rc::downgrade(self);
            later(system::practise, move |shown| {
                let this = this.upgrade();
                // The page was left meanwhile, or the window closed.
                if !this.as_ref().is_some_and(|this| this.root.is_mapped()) {
                    if let Ok(id) = shown {
                        take_away(id);
                    }
                    if let Some(this) = this {
                        // Back on the page, the person asks for the next.
                        this.lesson.borrow_mut().card_asked(None);
                        this.asked.set(false);
                        this.draw();
                    }
                    return;
                }
                let Some(this) = this else { return };
                this.lesson
                    .borrow_mut()
                    .card_asked(shown.as_ref().ok().copied());
                this.keep_card();
                if let Err(e) = shown {
                    this.asked.set(false);
                    (this.say)(&e, true);
                }
                this.draw();
            });
        }
        let now = self.lesson.borrow().clone();
        if now != before {
            self.draw();
        }
        if before.step() != Step::Learned
            && now.step() == Step::Learned
            && let Some(learned) = self.learned.borrow().as_ref()
        {
            learned();
        }
    }

    fn draw(self: &Rc<Self>) {
        ui::clear(&self.now);
        let lesson = self.lesson.borrow();
        let step = lesson.step();
        if step == Step::Learned {
            self.now.append(&ui::notice(
                "That's all. These keys work everywhere, whatever the agent is doing.",
                Tone::Good,
            ));
            let list = ui::list();
            for (what, name) in [
                ("Say no", "deny"),
                ("Say yes", "approve"),
                ("Stop the agent", "stop"),
            ] {
                let row = ui::Row::new(what, "").with(&shortcut_keys(name));
                list.append(row.root());
            }
            self.now.append(&list);
            return;
        }
        if let Some(obstacle) = lesson.obstacle() {
            self.draw_obstacle(obstacle);
            return;
        }
        let card = ui::card();
        self.now.append(&card);
        let conversation = crate::shortcuts::said("conversation");
        let stopped = format!(
            "This is how it looks: it does nothing until you start it again, here or in the conversation{}.",
            conversation.map_or_else(String::new, |keys| format!(" ({keys})"))
        );
        let (part, title, words) = match step {
            Step::Deny => (
                1,
                "Say no",
                "When skyarch wants to do something that matters, a card comes up at the top of \
                 the screen. Only your hands answer it, with these keys or the mouse: nothing that \
                 is said aloud does, not even “yes”. Say no to this one.",
            ),
            Step::Approve => (2, "Say yes", "Now a card that you allow."),
            Step::Stop => (
                3,
                "Stop the agent",
                "This stops the system agent at once, in the middle of anything. Press the keys now.",
            ),
            Step::Start | Step::Learned => (3, "The agent is stopped", stopped.as_str()),
        };
        card.append(&ui::detail(&format!("{part} of 3")));
        card.append(&ui::title(title));
        card.append(&ui::muted(words));
        match step {
            Step::Deny | Step::Approve => {
                if let Some(why) = lesson.again().and_then(|answer| again(step, answer)) {
                    card.append(&ui::notice(why, Tone::Plain));
                }
                if lesson.card_is_up() {
                    let name = if step == Step::Deny {
                        "deny"
                    } else {
                        "approve"
                    };
                    card.append(&shortcut_keys(name));
                } else if !self.asked.get() {
                    let show = ui::button("Show the card", Variant::Solid);
                    show.set_halign(Align::Start);
                    let this = Rc::downgrade(self);
                    show.connect_clicked(move |show| {
                        show.set_sensitive(false);
                        if let Some(this) = this.upgrade() {
                            this.asked.set(true);
                            this.update();
                        }
                    });
                    card.append(&show);
                }
            }
            Step::Stop => card.append(&shortcut_keys("stop")),
            Step::Start | Step::Learned => {
                card.append(&self.start_button(Variant::Solid));
            }
        }
    }

    fn draw_obstacle(self: &Rc<Self>, obstacle: Obstacle) {
        let words = match obstacle {
            Obstacle::NoAgent => "The agent isn't running, so there is nothing to practise with.",
            Obstacle::Approval => {
                "A real question of the agent waits at the top of the screen. Answer it first."
            }
            Obstacle::Busy => {
                "Something is still being downloaded or installed, and stopping the agent would \
                 stop that too. This goes on when it's done, or do it later."
            }
            Obstacle::Working => {
                "The agent is working on a request, and stopping it would end that. This goes on when \
                 it's done, or do it later."
            }
        };
        self.now.append(&ui::notice(words, Tone::Plain));
        if obstacle == Obstacle::NoAgent {
            self.now.append(&self.start_button(Variant::Outline));
        }
    }

    /// The agent's coming back ends the step; the button waits for that.
    fn start_button(&self, variant: Variant) -> gtk::Button {
        let say = self.say.clone();
        let start = start::button(variant, move |why, error| say(why, error));
        start.set_halign(Align::Start);
        start
    }
}

/// Why the same is asked again.
fn again(step: Step, answer: Answer) -> Option<&'static str> {
    match (step, answer) {
        (_, Answer::Over) => Some("The card went away unanswered, which counts as no."),
        (Step::Deny, Answer::Approved) => Some("That was yes. Once more: this time say no."),
        (Step::Approve, Answer::Denied) => Some("That was no. Once more: this time say yes."),
        _ => None,
    }
}

/// Takes a practice card off the screen.
fn take_away(id: u32) {
    later(
        move || system::end_practice(id),
        |ended| {
            // Mostly that it has just been answered.
            if let Err(e) = ended {
                eprintln!("skyarch-shell: ending the practice: {e}");
            }
        },
    );
}
