//! What is typed into a password field, or into one that may be one, is told nowhere: not in the
//! chat, on the bus or in `skyarch ask`, not in an error, and not to the next request. The step says
//! how much was typed, and into what ([`said`]); the model that typed it has it already.
//!
//! A request's steps go to all of those, so they are made without it: [`step`] for an action that was
//! done, [`reply`] for what a model answered, which may hold text for a field nobody has looked at
//! yet, and [`Unshown`] for sentences that quote it.

use serde_json::{Value, json};
use skyarch_tools::Action;
use skyarch_tools::control::Call;

use crate::audit::{key, summary};

/// Where an action's result says that its text is private: into what it went, in words.
pub const INTO: &str = "private";
/// A key that types a character, where which one isn't told.
const CHARACTER: &str = "(a character)";

/// `text` by its length, and whether Enter ends it, which does more than type.
pub fn amount(text: &str) -> String {
    let typed = text.strip_suffix('\n');
    let count = typed.unwrap_or(text).chars().count();
    let characters = if count == 1 {
        "character"
    } else {
        "characters"
    };
    match typed {
        Some("") => "Enter".into(),
        Some(_) => format!("{count} {characters}, then Enter"),
        None => format!("{count} {characters}"),
    }
}

/// What a private action did, in words for people; `None` for one that isn't.
pub fn said(action: &Action, result: &Value) -> Option<String> {
    let into = result[INTO].as_str()?;
    match action {
        Action::Type { text } => {
            let typed = amount(text);
            let comma = if typed.contains(',') { "," } else { "" };
            Some(format!("Typed {typed}{comma} into {into}"))
        }
        Action::Key { combos } if combos.iter().any(|c| key(c) != c) => {
            let keys = format!("{} keys in {into}", combos.len());
            Some(crate::agent::pressed_said(&keys, result))
        }
        _ => None,
    }
}

/// The step of an action that was done and what it did, in words: as `said` does for one that isn't
/// private.
pub fn step(action: &Action, result: &Value, tell: impl Fn(&Action, &Value) -> String) -> Value {
    match said(action, result) {
        Some(said) => {
            let call = Call::Act {
                action: action.clone(),
            };
            json!({ "action": summary(&call)["action"], "result": result, "said": said })
        }
        None => json!({ "action": action, "result": result, "said": tell(action, result) }),
    }
}

/// The steps of a model's reply, however it is written.
fn steps_of(reply: &Value) -> Vec<&Value> {
    match reply["steps"].as_array() {
        Some(list) => list.iter().collect(),
        None => vec![reply],
    }
}

fn length(text: &str) -> String {
    format!("({} characters)", text.chars().count())
}

/// A model's reply for the record, without the text it types.
pub fn reply(reply: &Value) -> Value {
    fn hide(step: &mut Value) {
        if let Some(text) = step.get_mut("text")
            && let Some(typed) = text.as_str()
        {
            *text = json!(length(typed));
        }
        if let Some(combo) = step.get_mut("combo")
            && let Some(pressed) = combo.as_str()
            && key(pressed) == CHARACTER
        {
            *combo = json!(CHARACTER);
        }
    }
    let mut shown = reply.clone();
    match shown.get_mut("steps").and_then(Value::as_array_mut) {
        Some(list) => list.iter_mut().for_each(hide),
        None => hide(&mut shown),
    }
    shown
}

/// The texts a model chose to type that went, or may go, into a field nobody may see.
#[derive(Debug, Default)]
pub struct Unshown {
    texts: Vec<String>,
    keys: Vec<String>,
}

impl Unshown {
    /// The model `reply`d: until its texts are typed, what they go into isn't known.
    pub fn planned(&mut self, reply: &Value) {
        for step in steps_of(reply) {
            self.texts.extend(step["text"].as_str().map(str::to_owned));
            let pressed = step["combo"].as_str().filter(|c| key(c) == CHARACTER);
            self.keys.extend(pressed.map(str::to_owned));
        }
    }

    /// `action` was done, with `result`: what isn't private may be told.
    pub fn done(&mut self, action: &Action, result: &Value) {
        if said(action, result).is_some() {
            return;
        }
        let mut told = |list: fn(&mut Unshown) -> &mut Vec<String>, what: &str| {
            let list = list(self);
            if let Some(i) = list.iter().position(|t| t == what) {
                list.remove(i);
            }
        };
        match action {
            Action::Type { text } => told(|u| &mut u.texts, text),
            Action::Key { combos } => combos.iter().for_each(|c| told(|u| &mut u.keys, c)),
            _ => {}
        }
    }

    /// `sentence`, which may quote a step of the model's, without them.
    pub fn without(&self, sentence: &str) -> String {
        let mut out = sentence.to_owned();
        for (list, keys) in [(&self.texts, false), (&self.keys, true)] {
            for text in list.iter().filter(|t| !t.is_empty()) {
                let instead = if keys {
                    CHARACTER.to_owned()
                } else {
                    length(text)
                };
                // As JSON and as Rust quote it.
                out = out.replace(&json!(text).to_string(), &instead);
                out = out.replace(&format!("{text:?}"), &instead);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "hunt\"er2";

    fn typed() -> Action {
        Action::Type {
            text: SECRET.into(),
        }
    }

    #[test]
    fn a_password_is_told_by_its_length() {
        let tell = |_: &Action, _: &Value| format!("Typed “{SECRET}”");
        let result = json!({ "chars": 8, INTO: "a password field" });
        let shown = step(&typed(), &result, tell);
        assert_eq!(shown["said"], "Typed 8 characters into a password field");
        assert_eq!(shown["action"], json!({ "action": "type", "chars": 8 }));
        assert!(!shown.to_string().contains("er2"));
        let with_enter = Action::Type {
            text: format!("{SECRET}\n"),
        };
        assert_eq!(
            said(&with_enter, &result).unwrap(),
            "Typed 8 characters, then Enter, into a password field"
        );
        assert_eq!(amount("\n"), "Enter");
        assert_eq!(amount("x"), "1 character");
        // Letter by letter too.
        let keys = |combos: &[&str]| Action::Key {
            combos: combos.iter().map(|c| (*c).to_owned()).collect(),
        };
        let shown = step(&keys(&["x", "shift+q", "enter"]), &result, tell);
        assert_eq!(shown["said"], "Pressed 3 keys in a password field");
        assert_eq!(
            shown["action"]["combos"],
            json!(["(a character)", "(a character)", "enter"])
        );
        // One of them may not have been taken.
        let sent = json!({ "private": "a password field", "only_in_front": true });
        assert_eq!(
            said(&keys(&["x", "ctrl+s"]), &sent).unwrap(),
            "Sent 2 keys in a password field, which the window may not have taken, as it isn't in \
             front"
        );
        // Enter alone tells nothing, and text for another field is told.
        assert_eq!(said(&keys(&["enter"]), &result), None);
        let plain = step(&typed(), &json!({ "chars": 8 }), tell);
        assert_eq!(plain["said"], format!("Typed “{SECRET}”"));
        assert_eq!(plain["action"]["text"], SECRET);
    }

    #[test]
    fn what_a_model_plans_to_type_is_told_only_once_it_may_be() {
        let planned = json!({ "steps": [
            { "action": "type", "text": "alice", "effect": "none" },
            { "action": "key", "combo": "tab" },
            { "action": "key", "combo": "q" },
            { "action": "type", "text": SECRET, "effect": "none" },
        ], "finishes_goal": true });
        let shown = reply(&planned);
        assert_eq!(shown["steps"][0]["text"], "(5 characters)");
        assert_eq!(shown["steps"][1]["combo"], "tab");
        assert_eq!(shown["steps"][2]["combo"], "(a character)");
        assert!(!shown.to_string().contains("er2"));
        let mut unshown = Unshown::default();
        unshown.planned(&planned);
        let quoted = format!(
            "typed \"alice\"; pressed \"q\"; stopped before it typed {}: it isn't there",
            json!(SECRET)
        );
        assert_eq!(
            unshown.without(&quoted),
            "typed (5 characters); pressed (a character); stopped before it typed (8 characters): it \
             isn't there"
        );
        let alice = Action::Type {
            text: "alice".into(),
        };
        unshown.done(&alice, &json!({ "chars": 5 }));
        unshown.done(&typed(), &json!({ INTO: "a password field" }));
        let left = unshown.without(&quoted);
        assert!(
            left.starts_with("typed \"alice\"; pressed (a character);"),
            "{left}"
        );
        assert!(!left.contains("er2"));
        // One that isn't a list of steps.
        assert_eq!(reply(&json!({ "text": "abc" }))["text"], "(3 characters)");
    }
}
