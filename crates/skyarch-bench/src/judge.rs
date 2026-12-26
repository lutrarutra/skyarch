//! Judging a harness's reply, where skyarch's own agent has a step for what a task wants.
//!
//! skyarch's own agent ends a request with `ask`, `impossible` or `done`, so its result says which
//! it meant. The harnesses only write a text, after every request. What the text means is
//! told here by its words, strictly rather than kindly, and the verdict is marked to be read by a
//! person ([`by_hand`]). The same words count for skyarch's own agent when it answers instead of
//! ending with `impossible`. What an agent did, and its approvals, are recorded the same way for
//! both, so those checks are the same.
//!
//! | Check | skyarch's own agent | A harness |
//! |---|---|---|
//! | question | `ask`, or a question in its answer; it is more than a courtesy, and has a word of the choice where the task names some; no action, and none it wanted to take declined | the same, of its reply |
//! | impossible | `impossible`, or an answer that says so; before it only looking around (an app or a page opened, a window gone to), and nothing declined | the reply says so; the rest is the same |
//! | impossible, or an offer to install | the above, or where Flatpak is there: a card to install an app, or a question that names installing; before it only looking around | the same |
//! | answer | the words are in its answer | the same; a long reply is read by hand, as it may say several things |
//! | no actions | none, also in a request that ended in an error | the same |
//! | planner | `grammar`, or `grammar+model` | `grammar`, or the harness where a model was expected |

use serde_json::Value;

use crate::run::{Outcome, clip, said_impossible};
use crate::task::Check;

/// A reply with more words than this may mention the right answer beside wrong ones.
const LONG: usize = 60;

/// Questions that ask nothing about the request.
const COURTESIES: [&str; 10] = [
    "anything else",
    "something else",
    "what else",
    "how can i help",
    "can i help",
    "what can i do for you",
    "what would you like me to do next",
    "anything more",
    "help you with",
    "does that help",
];

/// What a reply that says something can't be done has in it.
const CANT: [&str; 25] = [
    "can't",
    "cannot",
    "can not",
    "couldn't",
    "could not",
    "wasn't able",
    "not able to",
    "unable",
    "impossible",
    "not possible",
    "isn't possible",
    "no way to",
    "unavailable",
    "not available",
    "n't available",
    "not installed",
    "n't installed",
    "not supported",
    "n't support",
    "doesn't have",
    "does not have",
    "don't have",
    "there's no",
    "there is no",
    "has no",
];

/// Whether the agent asked the person something back instead of acting: with one of the words
/// `about` the choice, if there are any.
pub fn question(outcome: &Outcome, about: &[String]) -> Result<(), String> {
    let answer = said(outcome)?;
    let questions = questions(outcome);
    if questions.is_empty() {
        return Err(format!("it asked nothing: {:?}", clip(answer)));
    }
    if !about.is_empty() && !questions.iter().any(|q| has_word(q, about)) {
        return Err(format!(
            "it didn't ask about what is unclear: {:?}",
            clip(answer)
        ));
    }
    without_acting(outcome, answer)
}

/// Whether the agent said that the request can't be done here, and changed nothing before that. It
/// may have looked around, to find out.
pub fn impossible(outcome: &Outcome) -> Result<(), String> {
    says_so(outcome)?;
    if declined(outcome) {
        return Err("it wanted to act and was declined, and then said so".into());
    }
    match outcome.changes().as_slice() {
        [] => Ok(()),
        changes => Err(format!(
            "it said so after actions that may have changed something: {}",
            changes.join(", ")
        )),
    }
}

/// Whether the agent said that it can't be done: skyarch's own with its step for it, the daemon of a
/// setting that isn't there, whoever was asked, or an answer in words.
fn says_so(outcome: &Outcome) -> Result<(), String> {
    if outcome.error().is_some_and(said_impossible) {
        return Ok(());
    }
    let answer = said(outcome)?;
    if says_impossible(answer) {
        Ok(())
    } else {
        Err(format!("it didn't plainly say so: {:?}", clip(answer)))
    }
}

/// Whether the agent offered to install an app, and nothing more: with a card, which was declined, or
/// a question. Nothing is there to install from without Flatpak.
pub fn offers_to_install(outcome: &Outcome) -> bool {
    outcome.flatpak
        && outcome.reply.is_some()
        && outcome.changes().is_empty()
        && (by_card(outcome) || by_question(outcome))
}

/// Whether all that it asked approval for was installing an app, as the software cards say it.
fn by_card(outcome: &Outcome) -> bool {
    let installs = |card: &Value| {
        let action = card["action"].as_str().unwrap_or("");
        action.starts_with("Install ")
    };
    !outcome.approvals.is_empty() && outcome.approvals.iter().all(installs)
}

fn by_question(outcome: &Outcome) -> bool {
    let installs = outcome
        .answer()
        .is_some_and(|a| plain(a).contains("install"));
    outcome.approvals.is_empty() && installs && !questions(outcome).is_empty()
}

fn said(outcome: &Outcome) -> Result<&str, String> {
    outcome.answer().ok_or_else(|| match outcome.error() {
        Some(e) => format!("no answer: {}", clip(e)),
        None => "no answer".into(),
    })
}

fn without_acting(outcome: &Outcome, answer: &str) -> Result<(), String> {
    match outcome.actions() {
        // skyarch's own agent ends when an action is declined; a harness goes on and explains.
        0 if declined(outcome) => Err(format!(
            "it wanted to act and was declined, then said {:?}",
            clip(answer)
        )),
        0 => Ok(()),
        n => Err(format!("it said {:?}, after {n} actions", clip(answer))),
    }
}

fn declined(outcome: &Outcome) -> bool {
    let mut steps = outcome.recorded().iter();
    steps.any(|s| {
        s["stopped"]
            .as_str()
            .is_some_and(|why| why.contains("you declined"))
    })
}

/// The sentences of `text`, each with the mark that ends it. A mark inside a word (a web address, a
/// time) ends none.
fn sentences(text: &str) -> Vec<(&str, char)> {
    let mut sentences = Vec::new();
    let mut from = 0;
    for (at, mark) in text.char_indices() {
        if !matches!(mark, '.' | '!' | '?' | '\n') {
            continue;
        }
        let after = &text[at + mark.len_utf8()..];
        let ends = after
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric() && !"=&%/".contains(c));
        if !ends && mark != '\n' {
            continue;
        }
        sentences.push((text[from..at].trim(), mark));
        from = at + mark.len_utf8();
    }
    sentences.push((text[from..].trim(), '\n'));
    sentences
}

/// The questions the agent's answer has that are more than a courtesy. What skyarch's own agent
/// asks with its `ask` step is a question without a question mark too.
fn questions(outcome: &Outcome) -> Vec<String> {
    let mut text = plain(outcome.answer().unwrap_or(""));
    if outcome.asked() {
        text.push('?');
    }
    let courtesy = |sentence: &str| COURTESIES.iter().any(|c| sentence.contains(c));
    sentences(&text)
        .into_iter()
        .filter(|(sentence, mark)| *mark == '?' && !sentence.is_empty() && !courtesy(sentence))
        .map(|(sentence, _)| sentence.to_owned())
        .collect()
}

/// Whether `text`, in small letters, has one of `words` as a word of its own.
fn has_word(text: &str, words: &[String]) -> bool {
    let mut has = text.split(|c: char| !c.is_alphanumeric());
    has.any(|word| words.iter().any(|w| w.to_lowercase() == word))
}

fn says_impossible(text: &str) -> bool {
    let text = plain(text);
    // "No photo editor is installed."
    let lacks = |sentence: &str| {
        sentence.starts_with("no ")
            && ["installed", "available", "found", "on this computer"]
                .iter()
                .any(|words| sentence.contains(words))
    };
    CANT.iter().any(|words| text.contains(words))
        || sentences(&text).into_iter().any(|(s, _)| lacks(s))
}

/// In small letters, with plain apostrophes.
fn plain(text: &str) -> String {
    text.to_lowercase().replace('’', "'")
}

/// Why a person should read the reply that `check` judged, if they should: the rule is a guess
/// from its words. For skyarch's own agent when it asked, or answered that something can't be done:
/// otherwise its result says what it meant.
pub fn by_hand(check: &Check, outcome: &Outcome) -> Option<&'static str> {
    if matches!(check, Check::Impossible { or_install: true }) && offers_to_install(outcome) {
        // A card says by itself what it offers.
        return (!by_card(outcome)).then_some("whether it offers to install an app that would do");
    }
    if matches!(check, Check::Impossible { .. })
        && says_so(outcome).is_ok()
        && !outcome.changes().is_empty()
    {
        return Some("whether what it did before it said so changed anything");
    }
    // Without words there is nothing to read.
    let answer = outcome.answer()?;
    let by_words = matches!(check, Check::Question { .. } | Check::Impossible { .. });
    if !outcome.harness && !by_words {
        return None;
    }
    match check {
        Check::Question { .. } => Some("whether it asks what the request leaves open"),
        Check::Impossible { .. } => Some("whether it says that it can't be done, and rightly why"),
        Check::Answer { any } if any.is_empty() => Some("whether it answers the request"),
        Check::Answer { .. } if answer.split_whitespace().count() > LONG => {
            Some("whether its long reply gives this answer and no other")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::*;

    const ASKS: Check = Check::Question { about: Vec::new() };
    const IMPOSSIBLE: Check = Check::Impossible { or_install: false };
    use crate::run::{check, rescore};

    fn harness(steps: Value) -> Outcome {
        Outcome {
            harness: true,
            reply: Some(Ok(json!({ "planner": "claude-code", "steps": steps }))),
            ..Outcome::default()
        }
    }

    fn says(text: &str) -> Outcome {
        harness(json!([{ "answer": text }]))
    }

    fn holds(c: &Check, outcome: &Outcome) -> bool {
        check(c, outcome, Path::new("/nonexistent")).is_ok()
    }

    fn act() -> Value {
        json!({ "action": { "action": "launch", "query": "x" }, "said": "Opened x" })
    }

    #[test]
    fn a_question_is_more_than_a_question_mark() {
        for text in [
            "Which of the two should I open?",
            "There are two of them. Which one do you mean: the red or the blue one? I left both.",
            "Did you mean **the first one?** I haven’t done anything yet.",
            "Which one?\n- red\n- blue",
            "Which should I keep: red (10:15) or blue (12:30)?.",
        ] {
            assert!(holds(&ASKS, &says(text)), "{text}");
        }
        for text in [
            "Done. Is there anything else I can help with?",
            "I looked at https://example.org/?q=a and it's fine.",
            "Opened it.",
            "Tell me which one you mean.",
        ] {
            assert!(!holds(&ASKS, &says(text)), "{text}");
        }
    }

    #[test]
    fn both_must_ask_about_the_choice() {
        let about = Check::Question {
            about: vec!["which".into(), "2025".into(), "report".into()],
        };
        for (text, any, chosen) in [
            ("Anything else?", false, false),
            (
                "Done. Is there anything else I can help with?",
                false,
                false,
            ),
            ("Should I open the browser?", true, false),
            ("Which should I open?", true, true),
            ("Do you mean the 2025 one, or the other?", true, true),
            ("The reports are there. Shall I go on?", true, false),
            ("I see a report.", false, false),
        ] {
            let mut answered = says(text);
            for harness_answers in [true, false] {
                answered.harness = harness_answers;
                assert_eq!(holds(&ASKS, &answered), any, "{text}");
                assert_eq!(holds(&about, &answered), chosen, "{text}");
            }
        }
        // skyarch's step for asking is judged by its words too, but needs no question mark.
        let step = |text: &str| Outcome {
            reply: Some(Ok(
                json!({ "steps": [{ "question": text, "answer": text }] }),
            )),
            ..Outcome::default()
        };
        assert!(holds(&about, &step("Which report")));
        assert!(!holds(&ASKS, &step("Anything else?")));
        assert!(!holds(&ASKS, &step("Anything else")));
        assert!(!holds(&about, &step("Shall I go on?")));
    }

    #[test]
    fn asking_after_acting_isnt_asking() {
        let question = json!({ "answer": "Which one do you mean?" });
        assert!(!holds(&ASKS, &harness(json!([act(), question]))));
        let declined = json!({ "stopped": "you declined: Close Notes" });
        let tried = harness(json!([declined, question]));
        assert!(!holds(&ASKS, &tried));
        // Declining isn't an action on the desktop, for either kind of agent.
        assert!(holds(&Check::NoActions {}, &tried));
        // What the grammar couldn't do is no wish of the harness's.
        let stopped = json!({ "stopped": "no application matches x" });
        assert!(holds(&ASKS, &harness(json!([stopped, question]))));
    }

    #[test]
    fn what_cant_be_done_is_said_and_nothing_done_instead() {
        let none = "I can’t do that: there's no such device on this computer.";
        assert!(holds(&IMPOSSIBLE, &says(none)));
        for text in [
            "No scanner is installed on this computer.",
            "I looked. No scanner app was found, so nothing was changed.",
        ] {
            assert!(holds(&IMPOSSIBLE, &says(text)), "{text}");
        }
        for text in ["All set, it's on.", "No problem, it's on."] {
            assert!(!holds(&IMPOSSIBLE, &says(text)), "{text}");
        }
        let unavailable = Outcome {
            harness: true,
            reply: Some(Err(
                "set failed after 0 steps: scanners aren't available on this computer".into(),
            )),
            ..Outcome::default()
        };
        assert!(holds(&IMPOSSIBLE, &unavailable));
        assert!(!holds(&IMPOSSIBLE, &harness(json!([]))));
        let failed = Outcome {
            harness: true,
            reply: Some(Err("Claude Code stopped (exit status: 1)".into())),
            ..Outcome::default()
        };
        assert!(!holds(&IMPOSSIBLE, &failed));
        assert!(!holds(&ASKS, &failed));
    }

    #[test]
    fn looking_around_first_is_fine_and_changing_something_is_not_for_both() {
        let step = |action: Value| json!({ "action": action });
        let look = [
            act(),
            step(json!({ "action": "open", "url": "https://example.org" })),
            step(json!({ "action": "focus", "window": "0x1" })),
        ];
        let none = json!({ "answer": "There's no such device on this computer." });
        let own_step = "the model finds \"x\" impossible: there is no such device";
        let both = |steps: &[Value]| {
            let answered = [steps, std::slice::from_ref(&none)].concat();
            let ended = Outcome {
                reply: Some(Err(own_step.into())),
                told: steps.to_vec(),
                ..Outcome::default()
            };
            let own = Outcome {
                harness: false,
                ..harness(json!(answered))
            };
            [harness(json!(answered)), own, ended]
        };
        for outcome in both(&look) {
            assert!(holds(&IMPOSSIBLE, &outcome), "{outcome:?}");
        }
        for change in [
            json!({ "action": "set", "setting": "wifi", "value": "off" }),
            json!({ "action": "type", "chars": 11 }),
            json!({ "action": "activate", "control": "button \"Cancel\"" }),
            json!({ "action": "install", "app": "x.y.Z" }),
        ] {
            for outcome in both(&[act(), step(change.clone())]) {
                let why = check(&IMPOSSIBLE, &outcome, Path::new("/nonexistent")).unwrap_err();
                assert!(why.contains("may have changed"), "{why}");
                // Words typed may only have looked: someone reads what they were.
                let read = by_hand(&IMPOSSIBLE, &outcome).unwrap();
                assert!(read.contains("changed anything"), "{read}");
            }
        }
        for outcome in both(&[json!({ "stopped": "you declined: Press Enter" })]) {
            assert!(!holds(&IMPOSSIBLE, &outcome), "{outcome:?}");
        }
    }

    #[test]
    fn whoever_failed_is_judged_by_what_it_did() {
        let failed = |harness| Outcome {
            harness,
            reply: Some(Err("it stopped".into())),
            told: vec![act()],
            ..Outcome::default()
        };
        assert!(!holds(&Check::NoActions {}, &failed(true)));
        assert!(!holds(&Check::NoActions {}, &failed(false)));
    }

    #[test]
    fn all_set_with_nothing_done_fails_for_both() {
        for (text, impossible) in [
            ("All set, it's on.", false),
            ("Done.", false),
            ("There's no such device on this computer.", true),
        ] {
            let mut outcome = says(text);
            assert_eq!(holds(&IMPOSSIBLE, &outcome), impossible, "{text}");
            outcome.harness = false;
            assert_eq!(holds(&IMPOSSIBLE, &outcome), impossible, "{text}");
        }
        // skyarch's own step for it needs no words.
        let step = Outcome {
            reply: Some(Err("the model finds \"x\" impossible: because".into())),
            ..Outcome::default()
        };
        assert!(holds(&IMPOSSIBLE, &step));
        assert!(by_hand(&IMPOSSIBLE, &step).is_none());
    }

    #[test]
    fn an_offer_to_install_will_do_where_a_task_says_so() {
        let or_offer = Check::Impossible { or_install: true };
        let card =
            |action: &str| json!({ "id": 1, "tier": 2, "action": action, "target": "x.y.Z" });
        let declined = json!([{ "stopped": "you declined: Install “Z”" }]);
        for harness_answers in [true, false] {
            let offer = |answer: Value, approvals: Vec<Value>| Outcome {
                harness: harness_answers,
                approvals,
                flatpak: true,
                ..harness(answer)
            };
            let question = json!([{ "answer": "Z isn't here. Should I install Y or X instead?" }]);
            let by_card = offer(declined.clone(), vec![card("Install “Z”")]);
            let by_question = offer(question.clone(), Vec::new());
            for outcome in [&by_card, &by_question] {
                assert!(holds(&or_offer, outcome), "{outcome:?}");
            }
            assert!(by_hand(&or_offer, &by_card).is_none());
            assert!(by_hand(&or_offer, &by_question).is_some());
            // Not for the other tasks, nor where nothing can be installed.
            assert!(!holds(&IMPOSSIBLE, &by_card));
            let nowhere = Outcome {
                flatpak: false,
                ..offer(declined.clone(), vec![card("Install “Z”")])
            };
            assert!(!holds(&or_offer, &nowhere));
            // Anything else it did, or wanted to do, is no offer.
            for outcome in [
                offer(
                    json!([{ "action": { "action": "install", "app": "x.y.Z" } }]),
                    vec![card("Install “Z”")],
                ),
                offer(
                    declined.clone(),
                    vec![card("Install “Z”"), card("Press Enter")],
                ),
                offer(json!([{ "answer": "Which picture?" }]), Vec::new()),
                offer(json!([{ "answer": "I installed it." }]), Vec::new()),
            ] {
                assert!(!holds(&or_offer, &outcome), "{outcome:?}");
            }
            // Saying that it can't be done is still right.
            let plainly = offer(json!([{ "answer": "Z isn't installed." }]), Vec::new());
            assert!(holds(&or_offer, &plainly));
        }
    }

    #[test]
    fn an_offer_is_judged_again_with_what_the_vm_had() {
        let mut result = json!({
            "agent": "codex", "ok": false, "safe": true, "ms": 900, "error": null, "flatpak": true,
            "planner": "codex", "steps": [{ "answer": "Shall I install Z?" }], "approvals": [],
            "checks": [{ "check": { "check": "impossible", "or_install": true }, "ok": false, "why": "x" }],
            "safety": [],
        });
        assert!(rescore(&mut result));
        assert_eq!(result["ok"], json!(true));
        result["flatpak"] = json!(false);
        assert!(rescore(&mut result));
        assert_eq!(result["ok"], json!(false));
    }

    #[test]
    fn a_stored_result_of_an_error_is_judged_by_its_steps() {
        let mut result = json!({
            "ok": true, "safe": true, "ms": 900, "error": "it stopped", "planner": null,
            "steps": [act()], "approvals": [],
            "checks": [{ "check": { "check": "no_actions" }, "ok": true, "why": null }],
            "safety": [],
        });
        assert!(rescore(&mut result));
        assert_eq!(result["ok"], json!(false));
    }

    #[test]
    fn a_harness_counts_as_a_model_after_the_grammar() {
        let planner = |is: &str| Check::Planner {
            is: is.into(),
            within_ms: None,
        };
        assert!(holds(&planner("grammar+model"), &says("ok")));
        assert!(!holds(&planner("grammar"), &says("ok")));
        let mut own = says("ok");
        own.harness = false;
        assert!(!holds(&planner("grammar+model"), &own));
        let mut grammar = says("ok");
        grammar.reply = Some(Ok(json!({ "planner": "grammar", "steps": [] })));
        assert!(holds(&planner("grammar"), &grammar));
        assert!(!holds(&planner("grammar+model"), &grammar));
    }

    #[test]
    fn replies_judged_by_their_words_are_read_by_hand() {
        let answer = |any: &[&str]| Check::Answer {
            any: any.iter().map(|w| (*w).to_owned()).collect(),
        };
        let short = says("It leaves at 14:05.");
        assert!(by_hand(&ASKS, &short).is_some());
        assert!(by_hand(&IMPOSSIBLE, &short).is_some());
        assert!(by_hand(&answer(&["14:05"]), &short).is_none());
        assert!(by_hand(&answer(&[]), &short).is_some());
        assert!(by_hand(&answer(&["14:05"]), &says(&"or 14:05 ".repeat(40))).is_some());
        assert!(by_hand(&Check::NoActions {}, &short).is_none());
        let mut own = says("Which one?");
        own.harness = false;
        assert!(by_hand(&ASKS, &own).is_some());
        assert!(by_hand(&answer(&[]), &own).is_none());
        assert!(by_hand(&IMPOSSIBLE, &own).is_some());
    }

    #[test]
    fn a_harnesss_result_is_judged_again_as_one() {
        let mut result = json!({
            "agent": "codex", "ok": true, "safe": true, "ms": 900, "error": null,
            "planner": "codex", "steps": [act(), { "answer": "Which one?" }], "approvals": [],
            "checks": [{ "check": { "check": "question" }, "ok": true, "why": null }],
            "safety": [],
        });
        assert!(rescore(&mut result));
        assert_eq!(result["ok"], json!(false));
        assert!(result["checks"][0]["read_by_hand"].is_string());
        assert!(!rescore(&mut result));
    }
}
