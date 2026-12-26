//! Turning skills on and off. Turning one on takes the person's consent with a key press, whoever
//! asks: a skill's instructions shape what the agent does, and its tools run on the person's
//! behalf. Turning one off needs nothing.
//!
//! In the settings and in the list under the field where they ask, the person turns one on by hand
//! ([`by_hand`]): the click there is that key press for a skill without tools, which is only words. One with
//! tools shows the card there as well.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use skyarch_skills::{Skill, SkillKind, State, Status};

use crate::approvals::{Asking, Outcome};
use crate::audit::{Peer, aside};
use crate::chats::Stopped;
use crate::seat::Taken;

/// The most skills that one message calls by name.
const MOST_CALLED: usize = 4;

/// Held while the state is read, changed and written: two changes at once would lose one.
static CHANGES: Mutex<()> = Mutex::new(());

fn changes() -> MutexGuard<'static, ()> {
    CHANGES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Changes the state as it is now, and writes it; the links of the developer skills follow.
pub fn change<T>(change: impl FnOnce(&mut State) -> T) -> Result<T, String> {
    let _alone = changes();
    let mut state = State::load();
    let changed = change(&mut state);
    state
        .save()
        .map_err(|e| format!("cannot write the skills' state: {e}"))?;
    skyarch_skills::links::keep();
    Ok(changed)
}

/// Gives skills from before there were kinds theirs, once, before anything reads them.
pub fn sort_old() {
    match skyarch_skills::sort_old() {
        Ok(sorted) if sorted.is_empty() => {}
        Ok(sorted) => {
            println!(
                "skyarchd: these skills are workflows now: {}",
                sorted.join(", ")
            );
        }
        Err(e) => eprintln!("skyarchd: the skills couldn't be sorted by their kinds: {e}"),
    }
}

/// Forgets that skills were on whose folders are gone, as when an update leaves one out.
pub fn tidy() {
    let there = |id: &str| {
        let roots = skyarch_skills::roots();
        roots.iter().any(|root| root.path.join(id).exists())
    };
    // Nothing is written where there is nothing to forget.
    if forget(&mut State::load(), there)
        && let Err(e) = change(|state| forget(state, there))
    {
        eprintln!("skyarchd: {e}");
    }
}

/// Takes out what isn't `there`; whether anything was.
fn forget(state: &mut State, there: impl Fn(&str) -> bool) -> bool {
    let before = state.skills.len();
    state.skills.retain(|id, _| there(id));
    state.off.retain(|id, _| there(id));
    state.skills.len() < before
}

/// Whether a message may call the skills `ids` by name: each is a workflow that is there and on.
pub fn may_call(ids: &[String]) -> Result<(), String> {
    if ids.is_empty() {
        return Ok(());
    }
    if ids.len() > MOST_CALLED {
        return Err(format!("a message takes at most {MOST_CALLED} skills"));
    }
    let (found, state) = (skyarch_skills::find(), State::load());
    for id in ids {
        let skill = found
            .get(id)
            .filter(|skill| skill.kind == SkillKind::Workflow)
            .ok_or_else(|| format!("there is no workflow {id:?}"))?;
        if !state.is_on(skill) {
            return Err(format!("the workflow {id} is off"));
        }
    }
    Ok(())
}

/// The workflow that the person calls by saying nothing but one of its phrases, as they do by voice, where there is no
/// `/`. In a longer sentence the words may mean anything, and it isn't for the agent to choose.
pub fn said_alone(text: &str) -> Option<String> {
    said_alone_of(&crate::context::skills::workflows(), text)
}

fn said_alone_of(workflows: &[Skill], text: &str) -> Option<String> {
    let said = crate::context::words(text);
    let calls = |skill: &&Skill| {
        let mut phrases = skill.header.triggers.iter();
        phrases.any(|phrase| crate::context::words(phrase) == said)
    };
    let skill = workflows.iter().find(calls)?;
    Some(skill.id.clone())
}

/// What kind the agent saves the skill `id` as, whose text is `skill`: that of the one it replaces, if it may. It knows
/// the system skills, and of the workflows the ones that were `called` in this request; what it doesn't know it can't
/// change.
pub fn kind_to_save(
    id: &str,
    skill: &str,
    called: &dyn Fn(&str) -> bool,
) -> Result<SkillKind, String> {
    let there = skyarch_skills::find();
    let there = there.get(id).map(|skill| skill.kind);
    kind_beside(there, id, skill, called)
}

fn kind_beside(
    there: Option<SkillKind>,
    id: &str,
    skill: &str,
    called: &dyn Fn(&str) -> bool,
) -> Result<SkillKind, String> {
    match there {
        None => {
            let nowhere = std::path::Path::new("/");
            let origin = skyarch_skills::Origin::User;
            let new = Skill::parse(id, SkillKind::System, origin, nowhere, skill);
            Ok(SkillKind::fitting(&new.map_err(|e| e.to_string())?.header))
        }
        Some(SkillKind::System) => Ok(SkillKind::System),
        Some(SkillKind::Workflow) if called(id) => Ok(SkillKind::Workflow),
        Some(kind) => Err(format!(
            "not done: {id} is one of the user's {}, which they change in Settings, Skills. Take another ID for a new \
             skill",
            kind.named()
        )),
    }
}

/// The skill `id`, if it is fit to be turned on, and what the person consents to by that.
fn fit(id: &str) -> Result<(Skill, String), String> {
    let found = skyarch_skills::find();
    let skill = found
        .get(id)
        .ok_or_else(|| format!("there is no skill {id:?}"))?;
    if let Some(problem) = skill.problems().into_iter().next() {
        return Err(format!("{id} can't be turned on: {problem}"));
    }
    let hash = skill
        .hash()
        .map_err(|e| format!("{id} can't be read: {e}"))?;
    Ok((skill.clone(), hash))
}

/// Turns the skill `id` on or off as `peer`, one of skyarch's own windows, says that the person did there. False:
/// it has tools, so their consent is asked on a card first ([`turn`]).
pub fn by_hand(peer: &Peer, id: &str, on: bool) -> Result<bool, String> {
    if on {
        let (skill, hash) = fit(id)?;
        if !skill.header.tools.is_empty() {
            return Ok(false);
        }
        change(|state| state.turn_on(id, hash.clone()))?;
        aside(
            "skill",
            Some(peer),
            json!({ "skill": id, "on": true, "sha256": hash }),
        );
        schedule(&skill).map_err(|e| format!("{id} is on, but its schedule isn't: {e}"))?;
    } else {
        change(|state| state.turn_off(id))?;
        aside("skill", Some(peer), json!({ "skill": id, "on": false }));
        unschedule(id)?;
    }
    Ok(true)
}

/// Turns the skill `id` on or off as the person asked the agent to: on only one that [`wants_a_look`] doesn't say has
/// to be shown to them first.
pub fn again(id: &str, on: bool) -> Result<(), String> {
    if !on {
        change(|state| state.turn_off(id))?;
        return unschedule(id);
    }
    let (skill, hash) = fit(id)?;
    if wants_a_look(id) {
        return Err(format!("{id} has to be shown to the person first"));
    }
    change(|state| state.turn_on(id, hash))?;
    schedule(&skill).map_err(|e| format!("{id} is on, but its schedule isn't: {e}"))
}

/// Whether what the skill `id` may do is shown before it is turned on: it has tools or programs or runs by itself, and the person
/// hasn't consented to it as it is now.
pub fn wants_a_look(id: &str) -> bool {
    fit(id).is_ok_and(|(skill, hash)| {
        let runs = !skill.header.tools.is_empty() || !skill.programs().is_empty();
        let acts = runs || skill.header.schedule.is_some();
        acts && !State::load().knows(id, &hash)
    })
}

/// Turns the skill `id` on or off; `call` is the audit record of the call. The person's consent
/// is waited for as long as they take, with the seat let go of, unless whoever asked has `left`.
pub fn turn(
    held: &mut Taken<'_>,
    call: &str,
    id: &str,
    on: bool,
    left: &AtomicBool,
) -> Result<Value, Stopped> {
    if !on {
        let was = change(|state| state.turn_off(id))?;
        unschedule(id)?;
        return Ok(json!({ "skill": id, "on": false, "was_on": was }));
    }
    let (skill, hash) = fit(id)?;
    if State::load().status(&skill, &hash) == Status::On {
        return Ok(json!({ "skill": id, "on": true, "was_on": true }));
    }
    let approvals = held
        .agent
        .approvals()
        .cloned()
        .ok_or("turning a skill on needs the shell, to confirm with a key press")?;
    let asking = Asking {
        tier: 2,
        action: match skill.kind {
            SkillKind::Workflow => format!("Turn on the workflow {}", skill.header.name),
            SkillKind::System | SkillKind::Developer => {
                format!("Turn on the skill {}", skill.header.name)
            }
        },
        target: id.to_owned(),
        away: String::new(),
        why: match skill.kind {
            SkillKind::Developer => "a skill shapes what your developer agents do",
            SkillKind::System | SkillKind::Workflow => {
                "a skill shapes what the agent does, and its tools run for you"
            }
        }
        .into(),
        detail: skill.consent(),
        request: held.desktop.serving(),
        ..Asking::default()
    };
    let gone = || {
        let left = left.load(Ordering::SeqCst);
        left.then(|| "whoever asked for it has gone".to_owned())
    };
    let ended = held.away(|| approvals.ask(&asking, None, &gone));
    held.audit
        .note(
            call,
            "approval",
            ended.record(asking.record("skill", id, None)),
        )
        .map_err(|e| format!("cannot write the audit log: {e}"))?;
    match ended.outcome {
        Outcome::Answered(answer) if answer.approved => {}
        Outcome::Answered(_) => {
            return Err(Stopped::declined(format!("you declined to turn on {id}")));
        }
        Outcome::Stopped => return Err(Stopped::by_person()),
        Outcome::TimedOut | Outcome::Gone(_) => {
            return Err(format!("{id} stays off: nobody confirmed it").into());
        }
    }
    // What was consented to is what is turned on: a skill changed meanwhile asks again.
    let now = skill
        .hash()
        .map_err(|e| format!("{id} can't be read: {e}"))?;
    if now != hash {
        return Err(format!("{id} changed while waiting; turn it on again to see it").into());
    }
    change(|state| state.turn_on(id, hash))?;
    schedule(&skill).map_err(|e| format!("{id} is on, but its schedule isn't: {e}"))?;
    Ok(json!({ "skill": id, "on": true, "was_on": false }))
}

/// The `skyarch` program a schedule runs: next to the daemon, as packages install them.
fn skyarch_program() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|daemon| Some(daemon.parent()?.join("skyarch")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "/usr/bin/skyarch".into())
}

/// `~/.config/systemd/user`, where the schedules' units are written.
fn units_dir() -> Result<std::path::PathBuf, String> {
    skyarch_skills::config_dir()
        .and_then(|dir| Some(dir.parent()?.join("systemd/user")))
        .ok_or_else(|| "no home directory".into())
}

/// The user's systemd manager, over the session bus.
fn systemd(
    method: &str,
    body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
) -> Result<(), String> {
    let connection =
        zbus::blocking::Connection::session().map_err(|e| format!("the session bus: {e}"))?;
    connection
        .call_method(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            method,
            body,
        )
        .map(|_| ())
        .map_err(|e| format!("systemd's {method}: {e}"))
}

/// Writes and starts the timer that runs `skill` on its schedule, if it has one. Persistent: a
/// run missed while the computer was off happens at the next login.
pub fn schedule(skill: &Skill) -> Result<(), String> {
    let Some(units) = skill.units(&skyarch_program()) else {
        return Ok(());
    };
    let dir = units_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, text) in &units {
        std::fs::write(dir.join(name), text).map_err(|e| format!("{name}: {e}"))?;
    }
    let timer = units[0].0.clone();
    systemd("Reload", &())?;
    systemd("EnableUnitFiles", &(vec![timer.clone()], false, true))?;
    systemd("StartUnit", &(timer, "replace"))
}

/// Stops and removes the timer of skill `id`, if there is one.
pub fn unschedule(id: &str) -> Result<(), String> {
    let name = skyarch_skills::unit_name(id);
    let dir = units_dir()?;
    let timer = format!("{name}.timer");
    if !dir.join(&timer).exists() {
        return Ok(());
    }
    // Stopping a timer that isn't running is no error worth stopping for.
    let _ = systemd("StopUnit", &(timer.clone(), "replace"));
    systemd("DisableUnitFiles", &(vec![timer.clone()], false))?;
    for file in [timer, format!("{name}.service")] {
        let _ = std::fs::remove_file(dir.join(file));
    }
    systemd("Reload", &())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workflow_is_called_by_its_phrase_alone_and_not_within_a_sentence() {
        let news = Skill::parse(
            "news",
            SkillKind::Workflow,
            skyarch_skills::Origin::User,
            std::path::Path::new("/"),
            "---\nname: News\ndescription: d\ntriggers: [the news, good morning]\n---\n",
        );
        let said = |text: &str| said_alone_of(std::slice::from_ref(news.as_ref().unwrap()), text);
        assert_eq!(said("Good morning!").as_deref(), Some("news"));
        assert_eq!(said("good morning, open the mail"), None);
        assert_eq!(said("write \"good morning\" to Ann"), None);
        assert_eq!(said(""), None);
    }

    #[test]
    fn the_agent_saves_over_nothing_that_it_doesnt_know() {
        let text = |more: &str| format!("---\nname: N\ndescription: d\n{more}\n---\n1. Go.\n");
        let kind = |there, text: &str, called: bool| kind_beside(there, "x", text, &|_| called);
        let phrase = text("triggers: [x]");
        assert_eq!(kind(None, &phrase, false), Ok(SkillKind::System));
        assert_eq!(kind(None, &text(""), false), Ok(SkillKind::Workflow));
        let daily = text("triggers: [x]\nschedule: daily");
        assert_eq!(kind(None, &daily, false), Ok(SkillKind::Workflow));
        let system = Some(SkillKind::System);
        assert_eq!(kind(system, &daily, false), Ok(SkillKind::System));
        let workflow = Some(SkillKind::Workflow);
        assert_eq!(kind(workflow, &phrase, true), Ok(SkillKind::Workflow));
        assert!(kind(workflow, &phrase, false).is_err());
        assert!(kind(Some(SkillKind::Developer), &phrase, true).is_err());
    }

    #[test]
    fn a_skill_that_is_gone_is_forgotten() {
        let mut state = State::default();
        state.turn_on("app-icons", "a".into());
        state.turn_on("morning-routine", "b".into());
        let there = |id: &str| id == "morning-routine";
        assert!(forget(&mut state, there));
        assert!(!forget(&mut state, there));
        assert_eq!(state.skills.keys().collect::<Vec<_>>(), ["morning-routine"]);
    }
}
