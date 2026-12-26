//! Choosing a person's own build of skyarch (docs/own-builds.md). It takes their consent with a key press or a click,
//! whoever asks: a build is a program that sees the screen and types. One that changes what keeps the person safe
//! takes a second consent, for that alone.
//!
//! Going back to the official version takes none, and doesn't go through the daemon.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};
use skyarch_hypr::{Instance, lua_string};
use skyarch_own::{Build, Places};

use crate::approvals::{Asking, Fact, Outcome};
use crate::chats::Stopped;
use crate::develop::{self, Said};
use crate::seat::Taken;

/// Has programs that start from now on be of build `id`, once the person said yes; `call` is the audit record of the
/// call. Nothing is started here. The chat whose developer agent `asker` is of hears what the person said.
pub fn choose(
    held: &mut Taken<'_>,
    call: &str,
    id: &str,
    asker: u32,
    left: &AtomicBool,
) -> Result<Value, Stopped> {
    let places = Places::user().ok_or_else(|| "no home folder".to_owned())?;
    let build = places.read(id)?;
    let approvals = held
        .agent
        .approvals()
        .cloned()
        .ok_or("using a build of your own needs the shell, to confirm with a key press")?;
    let gone = || {
        let left = left.load(Ordering::SeqCst);
        left.then(|| "whoever asked for it has gone".to_owned())
    };
    for mut asking in cards(&build) {
        asking.request = held.desktop.serving();
        let ended = held.away(|| approvals.ask(&asking, None, &gone));
        held.audit
            .note(
                call,
                "approval",
                ended.record(asking.record("own_build", id, None)),
            )
            .map_err(|e| format!("cannot write the audit log: {e}"))?;
        match ended.outcome {
            Outcome::Answered(answer) if answer.approved => {}
            Outcome::Answered(_) => {
                develop::answered(held, asker, Said::No);
                return Err(Stopped::declined(
                    "you declined to use your own version".to_owned(),
                ));
            }
            Outcome::Stopped => return Err(Stopped::by_person()),
            Outcome::TimedOut | Outcome::Gone(_) => {
                develop::answered(held, asker, Said::Nothing);
                return Err("nothing is switched: nobody confirmed it".to_owned().into());
            }
        }
    }
    // What was consented to is what is chosen.
    if places.read(id)? != build {
        return Err(format!("{id} changed while waiting: ask again to see it").into());
    }
    // Told first: from the choice on, the shell that Hyprland starts for a key is the other build's, and this daemon
    // takes no answers from it.
    let said = match places.session_knows() {
        true => Said::Now,
        false => Said::AtLogin,
    };
    develop::answered(held, asker, said);
    places.choose(id)?;
    tell_shell();
    Ok(json!({ "build": id }))
}

/// Has the shell say so where it counts only from the next login. It is chosen, whether that hears of it or not.
fn tell_shell() {
    let word = format!("hl.dsp.event({})", lua_string(skyarch_own::CHOSEN));
    if let Err(e) = Instance::find().and_then(|hyprland| hyprland.dispatch(&word)) {
        eprintln!("skyarchd: the shell doesn't hear which version was chosen: {e}");
    }
}

/// What the person is asked, one after the other: whether to use the build, and whether to do so though it changes what
/// keeps them safe.
fn cards(build: &Build) -> Vec<Asking> {
    let changes: Vec<String> = build
        .changes
        .iter()
        .map(|change| format!("{}: {}", change.name, change.why))
        .collect();
    let mut cards = vec![Asking {
        tier: 2,
        action: "Use your own version of skyarch".into(),
        target: build.count(),
        why: "it takes the official version's place: it sees your screen and acts for you".into(),
        detail: changes.join("\n\n"),
        ..Asking::default()
    }];
    let guards = build.guards();
    if !guards.is_empty() {
        let facts = build
            .changes
            .iter()
            .filter(|change| !change.guards.is_empty());
        cards.push(Asking {
            tier: 2,
            action: "Use it although it changes what keeps you safe".into(),
            target: guards.join(", "),
            why: "the official version protects you there in ways that this one may not".into(),
            facts: facts
                .map(|change| Fact {
                    about: "warning",
                    text: format!("“{}” changes {}", change.name, change.guards.join(", ")),
                    care: true,
                })
                .collect(),
            ..Asking::default()
        });
    }
    cards
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyarch_own::Change;

    fn change(name: &str, guards: &[&str]) -> Change {
        Change {
            name: name.into(),
            why: "Because.".into(),
            feature: None,
            guards: guards.iter().map(|&guard| guard.into()).collect(),
        }
    }

    #[test]
    fn what_keeps_the_person_safe_is_asked_about_by_itself() {
        let mut build = Build {
            changes: vec![change("Seconds in the clock", &[])],
            ..Build::default()
        };
        let one = cards(&build);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].tier, 2);
        assert_eq!(one[0].detail, "Seconds in the clock: Because.");
        build
            .changes
            .push(change("Ask less", &["what it asks you for"]));
        let two = cards(&build);
        assert_eq!(two.len(), 2);
        assert_eq!(two[1].target, "what it asks you for");
        assert_eq!(two[1].facts.len(), 1);
        assert!(two[1].facts[0].care);
        assert_eq!(
            two[1].facts[0].text,
            "“Ask less” changes what it asks you for"
        );
    }
}
