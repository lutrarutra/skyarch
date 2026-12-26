//! The agents' to-do list: one tool for all of them, whose list the chat shows with the request's
//! steps, so that the person sees what is done and what is next.
//!
//! The agent gives the whole list each time, and it takes the place of the one before. Nothing here
//! does anything, and an entry marked done proves nothing: the steps are what was done.

use serde_json::{Value, json};
use skyarch_tools::control::{Todo, TodoState};

use crate::settled;

/// The most entries, and the longest, in characters: what stays readable beside the steps.
pub const MAX_ITEMS: usize = 12;
pub const MAX_TEXT: usize = 100;

/// The list as it is shown: each entry in one line. The error tells the agent what is wrong with it.
pub fn checked(items: Vec<Todo>) -> Result<Vec<Todo>, String> {
    if items.is_empty() || items.len() > MAX_ITEMS {
        return Err(format!(
            "the list has 1 to {MAX_ITEMS} entries, not {}",
            items.len()
        ));
    }
    items
        .into_iter()
        .enumerate()
        .map(|(at, item)| {
            let words: Vec<&str> = item.text.split_whitespace().collect();
            let text = words.join(" ");
            match text.chars().count() {
                0 => Err(format!("entry {} has no text", at + 1)),
                n if n > MAX_TEXT => Err(format!(
                    "entry {} has more than {MAX_TEXT} characters",
                    at + 1
                )),
                _ => Ok(Todo { text, ..item }),
            }
        })
        .collect()
}

/// The list for the chat, as a step that takes the place of the one before.
pub fn step(items: &[Todo]) -> Value {
    let item = |item: &Todo| json!({ "text": settled::breakable(&settled::visible(&item.text)), "state": item.state });
    json!({ "todo": items.iter().map(item).collect::<Vec<_>>() })
}

/// What the agent gets.
pub fn told(items: &[Todo]) -> Value {
    let done = items.iter().filter(|i| i.state == TodoState::Done).count();
    json!({ "shown": true, "done": done, "of": items.len() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(text: &str, state: TodoState) -> Todo {
        Todo {
            text: text.into(),
            state,
        }
    }

    #[test]
    fn a_list_is_short_and_in_lines() {
        let list = checked(vec![
            item(" Find\n the page ", TodoState::Done),
            item("Write it down", TodoState::Now),
            item("Tell", TodoState::Next),
        ])
        .unwrap();
        assert_eq!(
            step(&list),
            json!({ "todo": [
                { "text": "Find the page", "state": "done" },
                { "text": "Write it down", "state": "now" },
                { "text": "Tell", "state": "next" },
            ] })
        );
        assert_eq!(told(&list), json!({ "shown": true, "done": 1, "of": 3 }));
        assert!(checked(Vec::new()).is_err());
        assert!(checked(vec![item(" ", TodoState::Next)]).is_err());
        assert!(checked(vec![item(&"a".repeat(101), TodoState::Next)]).is_err());
        assert!(checked(vec![item("a", TodoState::Next); 13]).is_err());
    }

    #[test]
    fn a_list_shows_what_cant_be_seen() {
        let step = step(&[item("a\u{202e}b", TodoState::Next)]);
        assert!(!step.to_string().contains('\u{202e}'), "{step}");
    }
}
