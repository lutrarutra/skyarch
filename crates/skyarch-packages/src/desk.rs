//! Who may have what done: one job at a time, and nothing without a plan.
//!
//! A program asks what installing or removing packages comes to, or an upgrade, and gets the plan with a
//! number. With that number it has the plan carried out: itself only, once, and within ten
//! minutes. A plan that isn't there any more is told as one that no longer fits, so that it is made
//! and asked about anew. polkit is asked at that moment, for each plan anew, and shows the person a message
//! made here from the plan. What the caller says about it isn't shown.

use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::job::{Applied, Done, Event, Failed, Job};
use crate::plan::{self, Plan};
use crate::system::{Asking, System, action};
use crate::worker::Runner;

/// How long a plan can be carried out.
const PLAN_LASTS: Duration = Duration::from_secs(600);
/// How many plans are kept of one program, which may ask for several of its chats, and of all.
const MAX_OWN: usize = 8;
const MAX_PLANS: usize = 32;

/// What a plan is wanted for.
#[derive(Debug, Clone, Copy)]
pub enum Wants<'a> {
    /// Installing these, with the upgrade that belongs to it.
    Install(&'a [String]),
    Upgrade,
    /// Removing these, with what only they needed.
    Remove(&'a [String]),
}

/// Why something isn't even begun.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The person, or polkit's rules, don't allow it.
    NotAllowed(String),
    /// Another job is being done.
    Busy,
    /// The request makes no sense: a name that is none.
    Invalid(String),
    /// Something here doesn't work.
    Trouble(String),
}

/// What came of a job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Answer {
    /// What it comes to; `id` is what carries it out, or empty where there is nothing to do.
    Plan {
        id: String,
        plan: Plan,
    },
    Applied(Applied),
    Failed(Failed),
    /// It was given up as the caller wanted, and nothing of the system was changed.
    Stopped,
}

#[derive(Debug)]
struct Kept {
    id: String,
    caller: String,
    plan: Plan,
    made: Instant,
}

#[derive(Debug)]
struct Current {
    caller: String,
    stop: Arc<AtomicBool>,
    /// The question that is before the person.
    asking: Option<String>,
}

#[derive(Debug)]
struct State {
    plans: Vec<Kept>,
    current: Option<Current>,
    /// When the last job ended, or the service began.
    since: Instant,
    /// The packages were changed: this program may be an old one by now, and every plan is.
    over: bool,
    /// No more jobs are taken.
    closed: bool,
}

/// See the module.
#[derive(Debug)]
pub struct Desk {
    runner: Box<dyn Runner>,
    system: Box<dyn System>,
    state: Mutex<State>,
}

/// The job that is being done; when it goes, the next one may come.
struct Turn<'a> {
    desk: &'a Desk,
    stop: Arc<AtomicBool>,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut state = self.desk.state();
        state.current = None;
        state.since = Instant::now();
    }
}

impl Desk {
    pub fn new(runner: Box<dyn Runner>, system: Box<dyn System>) -> Desk {
        Desk {
            runner,
            system,
            state: Mutex::new(State {
                plans: Vec::new(),
                current: None,
                since: Instant::now(),
                over: false,
                closed: false,
            }),
        }
    }

    /// What it comes to; nothing of the system is changed.
    pub fn plan(
        &self,
        caller: &str,
        wants: Wants<'_>,
        news: &mut dyn FnMut(&Event),
    ) -> Result<Answer, Refusal> {
        let checked = |names| plan::names(names).map_err(Refusal::Invalid);
        let job = match wants {
            Wants::Install(names) => Job::Plan {
                names: checked(names)?,
            },
            Wants::Upgrade => Job::Plan { names: Vec::new() },
            Wants::Remove(names) => Job::PlanRemoval {
                names: checked(names)?,
            },
        };
        self.check(caller, action::PLAN, None)?;
        let turn = self.turn(caller)?;
        let done = self.runner.run(&job, news, &|| turn.stopped());
        Ok(match done {
            Ok(Some(Done::Plan(plan))) if plan.is_empty() => Answer::Plan {
                id: String::new(),
                plan,
            },
            Ok(Some(Done::Plan(plan))) => Answer::Plan {
                id: self.keep(caller, plan.clone())?,
                plan,
            },
            Ok(Some(_)) => return Err(Refusal::Trouble("the job did something else".into())),
            Ok(None) => Answer::Stopped,
            Err(failed) => Answer::Failed(failed),
        })
    }

    /// Carries out the plan `id`, once the person has agreed.
    pub fn apply(
        &self,
        caller: &str,
        id: &str,
        news: &mut dyn FnMut(&Event),
    ) -> Result<Answer, Refusal> {
        let turn = self.turn(caller)?;
        let Some(plan) = self.take(caller, id) else {
            // Also of one that ended meanwhile: this service only stays while something is wanted.
            return Ok(Answer::Failed(Failed::changed(
                "what was planned is too old by now",
            )));
        };
        let by = self.system.user(caller).map_err(Refusal::Trouble)?;
        let action = match (plan.remove, plan.names.is_empty()) {
            (true, _) => action::REMOVE,
            (false, true) => action::UPGRADE,
            (false, false) => action::INSTALL,
        };
        let message = message(&plan);
        let asking = Asking {
            id,
            message: &message,
        };
        if let Some(current) = &mut self.state().current {
            current.asking = Some(id.to_owned());
        }
        let allowed = self.check(caller, action, Some(asking));
        if let Some(current) = &mut self.state().current {
            current.asking = None;
        }
        if turn.stopped() {
            return Ok(Answer::Stopped);
        }
        allowed?;
        let mut awake: Option<OwnedFd> = None;
        let mut news = |event: &Event| {
            if matches!(event, Event::Lists | Event::Changing) && awake.is_none() {
                awake = self.system.stay_awake("Packages are being changed");
            }
            if matches!(event, Event::Changing) {
                let mut state = self.state();
                state.over = true;
                state.plans.clear();
            }
            news(event);
        };
        let job = Job::Apply { plan, by };
        let done = self.runner.run(&job, &mut news, &|| turn.stopped());
        drop(awake);
        Ok(match done {
            Ok(Some(Done::Applied(applied))) => Answer::Applied(applied),
            Ok(Some(_)) => return Err(Refusal::Trouble("the job did something else".into())),
            Ok(None) => Answer::Stopped,
            Err(failed) => Answer::Failed(failed),
        })
    }

    /// Gives up the job of `caller`, as far as it can be; whether it has one.
    pub fn cancel(&self, caller: &str) -> bool {
        self.stop(|current| current.caller == caller)
    }

    /// Forgets a program that ended: nobody is there to be told what comes of its job.
    pub fn gone(&self, caller: &str) {
        self.state().plans.retain(|kept| kept.caller != caller);
        self.cancel(caller);
    }

    /// Takes no more jobs, and gives up the one there is, as far as it can be.
    pub fn close(&self) {
        self.state().closed = true;
        self.stop(|_| true);
    }

    fn stop(&self, whose: impl Fn(&Current) -> bool) -> bool {
        let asking = match &self.state().current {
            Some(current) if whose(current) => {
                current.stop.store(true, Ordering::Release);
                current.asking.clone()
            }
            _ => return false,
        };
        if let Some(asking) = asking {
            self.system.withdraw(&asking);
        }
        true
    }

    /// How long the service is still needed if nothing more comes: `None` while a job is done.
    pub fn needed(&self, idle: Duration) -> Option<Duration> {
        let mut state = self.state();
        if state.current.is_some() {
            return None;
        }
        if state.over || state.closed {
            return Some(Duration::ZERO);
        }
        state.plans.retain(|kept| kept.made.elapsed() < PLAN_LASTS);
        let plans = state.plans.iter().map(|k| PLAN_LASTS - k.made.elapsed());
        let idle = idle.saturating_sub(state.since.elapsed());
        plans.chain([idle]).max()
    }

    fn check(&self, caller: &str, action: &str, asking: Option<Asking<'_>>) -> Result<(), Refusal> {
        match self.system.allows(caller, action, asking) {
            Ok(true) => Ok(()),
            Ok(false) => Err(Refusal::NotAllowed(match asking {
                Some(_) => "it wasn't allowed with an administrator's password".into(),
                None => "only who sits at this computer may ask that".into(),
            })),
            Err(why) => Err(Refusal::Trouble(why)),
        }
    }

    fn turn(&self, caller: &str) -> Result<Turn<'_>, Refusal> {
        let mut state = self.state();
        if state.current.is_some() || state.over || state.closed {
            return Err(Refusal::Busy);
        }
        let stop = Arc::new(AtomicBool::new(false));
        state.current = Some(Current {
            caller: caller.to_owned(),
            stop: stop.clone(),
            asking: None,
        });
        Ok(Turn { desk: self, stop })
    }

    /// Keeps the caller's plan, in the place of its oldest if it has too many.
    fn keep(&self, caller: &str, plan: Plan) -> Result<String, Refusal> {
        let id = number().map_err(Refusal::Trouble)?;
        let mut state = self.state();
        state.plans.retain(|kept| kept.made.elapsed() < PLAN_LASTS);
        let own = |kept: &Kept| kept.caller == caller;
        if state.plans.iter().filter(|kept| own(kept)).count() >= MAX_OWN
            && let Some(oldest) = state.plans.iter().position(own)
        {
            state.plans.remove(oldest);
        }
        if state.plans.len() >= MAX_PLANS {
            state.plans.remove(0);
        }
        state.plans.push(Kept {
            id: id.clone(),
            caller: caller.to_owned(),
            plan,
            made: Instant::now(),
        });
        Ok(id)
    }

    /// The caller's plan `id`, if it still may be carried out. It is used up by this.
    fn take(&self, caller: &str, id: &str) -> Option<Plan> {
        let mut state = self.state();
        state.plans.retain(|kept| kept.made.elapsed() < PLAN_LASTS);
        let mut plans = state.plans.iter();
        let at = plans.position(|kept| kept.caller == caller && kept.id == id)?;
        Some(state.plans.remove(at).plan)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Turn<'_> {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

/// A number that no plan had before, of this service or of one that ran earlier.
fn number() -> Result<String, String> {
    let mut bytes = [0; 16];
    let read = rustix::rand::getrandom(&mut bytes, rustix::rand::GetRandomFlags::empty())
        .map_err(|e| e.to_string())?;
    if read < bytes.len() {
        return Err("there are no random numbers".into());
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// What the person reads where the password is asked for: what is done, from the plan itself. Not who
/// wants it, as any program of theirs may ask.
fn message(plan: &Plan) -> String {
    let count = |n: usize| match n {
        1 => "1 package".to_owned(),
        n => format!("{n} packages"),
    };
    if plan.remove {
        let along = match plan.removals.len().saturating_sub(plan.names.len()) {
            0 => String::new(),
            n => format!(" with {} more that nothing else needs", count(n)),
        };
        return format!("Remove {}{along}.", listed(&plan.names));
    }
    let new: Vec<&str> = plan
        .added()
        .filter(|c| c.named)
        .map(|c| c.package.name.as_str())
        .collect();
    let mut parts = Vec::new();
    let others = plan.added().count() - new.len();
    match (new.as_slice(), others) {
        ([], 0) => {}
        ([], n) => parts.push(format!("install {}", count(n))),
        (names, 0) => parts.push(format!("install {}", listed(names))),
        (names, n) => parts.push(format!("install {} with {} more", listed(names), count(n))),
    }
    let upgraded = plan.upgraded().count();
    if upgraded > 0 {
        parts.push(format!("upgrade {}", count(upgraded)));
    }
    let removed: Vec<&str> = plan.removals.iter().map(|r| r.name.as_str()).collect();
    if !removed.is_empty() {
        parts.push(format!("remove {}", listed(&removed)));
    }
    let mut message = format!("{}.", listed(&parts));
    if let Some(first) = message.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    match plan.unsigned.as_slice() {
        [] => message,
        repos => {
            let repos: Vec<&str> = repos.iter().map(String::as_str).collect();
            format!(
                "{message} Packages of {} aren't checked for a signature.",
                listed(&repos)
            )
        }
    }
}

/// `a, b and c`; after the eighth it is only said how many more there are.
fn listed<T: AsRef<str>>(all: &[T]) -> String {
    const SHOWN: usize = 8;
    let all: Vec<&str> = all.iter().map(AsRef::as_ref).collect();
    let more = all.len().saturating_sub(SHOWN);
    let more_said = format!("{more} more");
    let mut shown: Vec<&str> = all.iter().take(SHOWN).copied().collect();
    if more > 0 {
        shown.push(&more_said);
    }
    match shown.split_last() {
        Some((last, [])) => (*last).to_owned(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::mpsc::{self, Sender};
    use std::thread;

    use super::*;
    use crate::plan::tests::vlc;
    use crate::testing::{change, removal, upgrade};

    /// Does what the test says instead of a worker.
    #[derive(Debug, Default)]
    pub(crate) struct Fake {
        pub jobs: Mutex<Vec<Job>>,
        /// Carrying out goes on until it is stopped.
        pub slow: bool,
        pub fails: Option<Failed>,
    }

    impl Runner for Arc<Fake> {
        fn run(
            &self,
            job: &Job,
            news: &mut dyn FnMut(&Event),
            stopped: &dyn Fn() -> bool,
        ) -> Result<Option<Done>, Failed> {
            self.jobs.lock().unwrap().push(job.clone());
            if let Some(failed) = &self.fails {
                return Err(failed.clone());
            }
            match job {
                Job::Plan { names } if names == &["nothing"] => {
                    Ok(Some(Done::Plan(Plan::default())))
                }
                Job::Plan { names } => Ok(Some(Done::Plan(Plan {
                    names: names.clone(),
                    ..vlc()
                }))),
                Job::PlanRemoval { names } => Ok(Some(Done::Plan(Plan {
                    remove: true,
                    names: names.clone(),
                    removals: vec![removal("vlc", None), removal("libvlc", None)],
                    ..Plan::default()
                }))),
                Job::Apply { .. } => {
                    if self.slow {
                        while !stopped() {
                            thread::sleep(Duration::from_millis(5));
                        }
                        return Ok(None);
                    }
                    news(&Event::Changing);
                    Ok(Some(Done::Applied(Applied::default())))
                }
            }
        }
    }

    /// Stands for polkit and the rest: `:1.7` is nobody who may do anything.
    #[derive(Debug, Default)]
    pub(crate) struct Around {
        pub asked: Mutex<Vec<(String, String, Option<String>)>>,
        pub says_no: bool,
        /// Told once the person is asked, who then doesn't answer until it is withdrawn.
        pub waits: Option<Mutex<Sender<()>>>,
        pub withdrawn: AtomicBool,
        pub awake: AtomicBool,
    }

    impl System for Arc<Around> {
        fn allows(
            &self,
            caller: &str,
            action: &str,
            asking: Option<Asking<'_>>,
        ) -> Result<bool, String> {
            let message = asking.map(|a| a.message.to_owned());
            let asked = (caller.to_owned(), action.to_owned(), message);
            self.asked.lock().unwrap().push(asked);
            if let (Some(waits), Some(_)) = (&self.waits, asking) {
                waits.lock().unwrap().send(()).unwrap();
                while !self.withdrawn.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(5));
                }
                return Ok(false);
            }
            Ok(caller != ":1.7" && !(self.says_no && asking.is_some()))
        }

        fn withdraw(&self, _id: &str) {
            self.withdrawn.store(true, Ordering::Release);
        }

        fn user(&self, _caller: &str) -> Result<u32, String> {
            Ok(1000)
        }

        fn stay_awake(&self, _why: &str) -> Option<OwnedFd> {
            self.awake.store(true, Ordering::Release);
            None
        }
    }

    pub(crate) fn desk(fake: Fake, around: Around) -> (Desk, Arc<Fake>, Arc<Around>) {
        let (fake, around) = (Arc::new(fake), Arc::new(around));
        let desk = Desk::new(Box::new(fake.clone()), Box::new(around.clone()));
        (desk, fake, around)
    }

    const ME: &str = ":1.5";

    fn planned(desk: &Desk, caller: &str) -> String {
        match desk.plan(caller, Wants::Install(&["vlc".into()]), &mut |_| {}) {
            Ok(Answer::Plan { id, plan }) => {
                assert_eq!(plan, vlc());
                id
            }
            other => panic!("{other:?}"),
        }
    }

    fn apply(desk: &Desk, caller: &str, id: &str) -> Result<Answer, Refusal> {
        desk.apply(caller, id, &mut |_| {})
    }

    /// Whether there was no such plan, which is told as one to make anew.
    fn unknown(answer: &Result<Answer, Refusal>) -> bool {
        matches!(answer, Ok(Answer::Failed(failed)) if failed.changed)
    }

    #[test]
    fn a_plan_is_carried_out_once_the_person_has_agreed_to_it() {
        let (desk, fake, around) = desk(Fake::default(), Around::default());
        let id = planned(&desk, ME);
        assert_eq!(
            apply(&desk, ME, &id),
            Ok(Answer::Applied(Applied::default()))
        );
        let asked = around.asked.lock().unwrap();
        let expected = [
            (ME.into(), action::PLAN.into(), None),
            (
                ME.into(),
                action::INSTALL.into(),
                Some("Install vlc with 1 package more.".into()),
            ),
        ];
        assert_eq!(*asked, expected);
        let jobs = fake.jobs.lock().unwrap();
        assert_eq!(
            jobs[1],
            Job::Apply {
                plan: vlc(),
                by: 1000
            }
        );
        assert!(around.awake.load(Ordering::Acquire));
        // It may be another program that is installed now.
        assert_eq!(desk.needed(Duration::from_secs(60)), Some(Duration::ZERO));
        drop((asked, jobs));
        assert_eq!(
            desk.plan(ME, Wants::Upgrade, &mut |_| {}),
            Err(Refusal::Busy)
        );
    }

    #[test]
    fn a_plan_is_its_caller_s_and_good_for_once() {
        let around = Around {
            says_no: true,
            ..Around::default()
        };
        let (desk, fake, _) = desk(Fake::default(), around);
        let id = planned(&desk, ME);
        for (caller, id) in [(":1.6", id.as_str()), (ME, ""), (ME, "1")] {
            assert!(unknown(&apply(&desk, caller, id)));
        }
        assert!(matches!(apply(&desk, ME, &id), Err(Refusal::NotAllowed(_))));
        assert!(unknown(&apply(&desk, ME, &id)));
        // Two of its chats plan something, and the first is approved last.
        let (older, newer) = (planned(&desk, ME), planned(&desk, ME));
        assert_ne!(older, newer);
        for id in [newer, older] {
            assert!(matches!(apply(&desk, ME, &id), Err(Refusal::NotAllowed(_))));
        }
        let jobs = fake.jobs.lock().unwrap();
        assert!(jobs.iter().all(|job| matches!(job, Job::Plan { .. })));
    }

    #[test]
    fn a_plan_goes_with_its_caller_and_with_time() {
        let (desk, _, _) = desk(Fake::default(), Around::default());
        let id = planned(&desk, ME);
        desk.gone(ME);
        assert!(unknown(&apply(&desk, ME, &id)));
        let id = planned(&desk, ME);
        desk.state().plans[0].made = Instant::now().checked_sub(PLAN_LASTS).unwrap();
        assert!(unknown(&apply(&desk, ME, &id)));
        let first = planned(&desk, ME);
        let mine: Vec<String> = (0..MAX_OWN).map(|_| planned(&desk, ME)).collect();
        assert_eq!(desk.state().plans.len(), MAX_OWN);
        assert!(desk.take(ME, &first).is_none());
        assert!(desk.take(ME, &mine[0]).is_some());
        for n in 0..2 * MAX_PLANS {
            planned(&desk, &format!(":2.{n}"));
        }
        assert_eq!(desk.state().plans.len(), MAX_PLANS);
    }

    #[test]
    fn nonsense_and_strangers_come_to_nothing() {
        let (desk, fake, around) = desk(Fake::default(), Around::default());
        for names in [
            vec![],
            vec!["-Syyu".to_owned()],
            vec!["/tmp/x.pkg.tar.zst".to_owned()],
        ] {
            let refused = desk.plan(ME, Wants::Install(&names), &mut |_| {});
            assert!(matches!(refused, Err(Refusal::Invalid(_))));
        }
        assert!(around.asked.lock().unwrap().is_empty());
        let refused = desk.plan(":1.7", Wants::Upgrade, &mut |_| {});
        assert!(matches!(refused, Err(Refusal::NotAllowed(_))));
        assert!(fake.jobs.lock().unwrap().is_empty());
    }

    #[test]
    fn where_there_is_nothing_to_do_nothing_can_be_done() {
        let (desk, _, _) = desk(Fake::default(), Around::default());
        let answer = desk.plan(ME, Wants::Install(&["nothing".into()]), &mut |_| {});
        assert!(matches!(answer, Ok(Answer::Plan { id, .. }) if id.is_empty()));
        assert!(unknown(&apply(&desk, ME, "")));
    }

    #[test]
    fn one_job_at_a_time_and_its_caller_can_give_it_up() {
        let fake = Fake {
            slow: true,
            ..Fake::default()
        };
        let (desk, _, _) = desk(fake, Around::default());
        let id = planned(&desk, ME);
        thread::scope(|scope| {
            let job = scope.spawn(|| apply(&desk, ME, &id));
            while desk.needed(Duration::ZERO).is_some() {
                thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                desk.plan(":1.6", Wants::Upgrade, &mut |_| {}),
                Err(Refusal::Busy)
            );
            assert!(!desk.cancel(":1.6"));
            assert!(!job.is_finished());
            assert!(desk.cancel(ME));
            assert_eq!(job.join().unwrap(), Ok(Answer::Stopped));
        });
        // Nothing was changed: the service goes on.
        assert!(!desk.cancel(ME));
        planned(&desk, ME);
    }

    #[test]
    fn the_question_is_taken_back_when_its_caller_ends() {
        let (tell, told) = mpsc::channel();
        let around = Around {
            waits: Some(Mutex::new(tell)),
            ..Around::default()
        };
        let (desk, fake, around) = desk(Fake::default(), around);
        let id = planned(&desk, ME);
        thread::scope(|scope| {
            let job = scope.spawn(|| apply(&desk, ME, &id));
            told.recv().unwrap();
            desk.gone(ME);
            assert_eq!(job.join().unwrap(), Ok(Answer::Stopped));
        });
        assert!(around.withdrawn.load(Ordering::Acquire));
        assert_eq!(fake.jobs.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_failure_is_told_and_the_service_goes_on() {
        let fake = Fake {
            fails: Some(Failed::new("no network")),
            ..Fake::default()
        };
        let (desk, _, _) = desk(fake, Around::default());
        let answer = desk.plan(ME, Wants::Upgrade, &mut |_| {});
        assert_eq!(answer, Ok(Answer::Failed(Failed::new("no network"))));
        assert!(desk.needed(Duration::from_secs(60)) > Some(Duration::from_secs(50)));
    }

    #[test]
    fn it_is_needed_while_a_plan_can_be_carried_out() {
        let (desk, _, _) = desk(Fake::default(), Around::default());
        assert_eq!(desk.needed(Duration::ZERO), Some(Duration::ZERO));
        planned(&desk, ME);
        assert!(desk.needed(Duration::ZERO) > Some(PLAN_LASTS - Duration::from_secs(5)));
        desk.close();
        assert_eq!(desk.needed(Duration::from_secs(60)), Some(Duration::ZERO));
        assert_eq!(
            desk.plan(ME, Wants::Upgrade, &mut |_| {}),
            Err(Refusal::Busy)
        );
    }

    #[test]
    fn a_removal_is_agreed_to_as_one() {
        let (desk, _, around) = desk(Fake::default(), Around::default());
        let names = ["vlc".to_owned()];
        let Ok(Answer::Plan { id, .. }) = desk.plan(ME, Wants::Remove(&names), &mut |_| {}) else {
            panic!("no plan")
        };
        apply(&desk, ME, &id).unwrap();
        let asked = around.asked.lock().unwrap();
        let message = "Remove vlc with 1 package more that nothing else needs.";
        let expected = (ME.into(), action::REMOVE.into(), Some(message.into()));
        assert_eq!(asked[1], expected);
        let refused = desk.plan(ME, Wants::Remove(&["-Rdd".into()]), &mut |_| {});
        assert!(matches!(refused, Err(Refusal::Invalid(_))));
    }

    #[test]
    fn the_message_says_what_the_plan_does() {
        let mut plan = Plan {
            changes: (0..12)
                .map(|n| upgrade(&format!("p{n}"), "1", "2"))
                .collect(),
            ..Plan::default()
        };
        assert_eq!(message(&plan), "Upgrade 12 packages.");
        plan.changes.push(change("vlc", "3-1", true));
        plan.changes.push(change("gimp", "3-1", true));
        plan.removals = vec![removal("mpv", Some("vlc"))];
        plan.unsigned = vec!["own".into()];
        assert_eq!(
            message(&plan),
            "Install vlc and gimp, upgrade 12 packages and remove mpv. Packages of own aren't checked for a signature."
        );
        let many: Vec<String> = (0..10).map(|n| n.to_string()).collect();
        assert_eq!(listed(&many), "0, 1, 2, 3, 4, 5, 6, 7 and 2 more");
    }
}
