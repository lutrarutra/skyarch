//! The texts a request put into a password field, or meant to, for as long as it runs: hidden in
//! whatever is told of it afterwards.
//!
//! A password can turn up again: a prompt runs out while it is typed and the shell shows it, or a
//! harness types it once more where the prompt has ended. So each text judged to go into a password
//! field, or into one that may be, is remembered here, in memory only ([`Secrets::judged`]), and is
//! left out of every later step, answer and error ([`Secrets::masked`]), also inside a longer line. A
//! card hides no part of what it approves: a command or a message with a text in it that surely went
//! into a password field ([`Secrets::certain`]) isn't asked about at all (`card.rs`), and one that only
//! may have been for a password is shown. A line that a terminal surely hid (`read -s`) counts as the
//! former once it is typed. In a terminal such a text isn't typed again but at a password prompt
//! (`line.rs`).

use serde_json::{Value, json};
use skyarch_tools::Action;
use skyarch_wayland::KeyCombo;

use crate::repeats::strokes;
use crate::settled::visible;

/// The shortest text hidden, in characters: one or two are in every other word.
const SHORTEST: usize = 3;
/// How many characters of one are hidden where a text is cut off (`…`), and from how many on it is
/// hidden inside a word too.
const PART: usize = 4;
const BACKSPACE: u32 = 0xff08;
const CUT: char = '…';

/// See the module's documentation.
#[derive(Default)]
pub struct Secrets {
    /// Each with whether the field surely was a password's.
    texts: Vec<(String, bool)>,
    /// What was typed into such a field in a row, in parts or key by key.
    run: String,
}

/// Its length only.
impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Secrets({})", self.texts.len())
    }
}

/// The character a key types, where the key alone tells it.
pub(crate) fn character(key: &KeyCombo) -> Option<char> {
    let code = match key.keysym {
        latin @ 0x20..=0xff => latin,
        unicode => unicode.checked_sub(0x0100_0000)?,
    };
    char::from_u32(code).filter(|_| key.types_a_character())
}

/// What `action` types after `run`, split at each key that does something else (Enter): the last is
/// what stands there at the end.
fn typed(mut run: String, action: &Action) -> Vec<String> {
    let mut whole = Vec::new();
    for key in strokes(action) {
        match character(&key) {
            Some(c) => run.push(c),
            None if key.keysym == BACKSPACE => {
                run.pop();
            }
            None => whole.push(std::mem::take(&mut run)),
        }
    }
    whole.push(run);
    whole
}

impl Secrets {
    /// `action` was judged to type into a password field, or what may be one; `certain` says that it
    /// is one.
    pub fn judged(&mut self, action: &Action, certain: bool) {
        // What comes after an Enter isn't for that field any more.
        let mut texts: Vec<String> = [String::new(), self.run.clone()]
            .into_iter()
            .filter_map(|run| typed(run, action).into_iter().next())
            .collect();
        if let Action::Type { text } = action {
            // With a tab in it, which is a key as well.
            texts.extend(text.split('\n').next().map(str::to_owned));
        }
        for text in texts {
            if let Some((_, was)) = self.texts.iter_mut().find(|(t, _)| *t == text) {
                *was |= certain;
            } else if text.chars().count() >= SHORTEST {
                self.texts.push((text, certain));
            }
        }
        // Of one that holds another, all is hidden.
        self.texts
            .sort_by_key(|(t, _)| std::cmp::Reverse(t.chars().count()));
    }

    pub fn is_empty(&self) -> bool {
        self.texts.is_empty()
    }

    /// Those that surely went into a password field. The others may be ordinary words, and a command
    /// with one of them is shown as it is.
    pub fn certain(&self) -> Secrets {
        Secrets {
            texts: self.texts.iter().filter(|(_, c)| *c).cloned().collect(),
            run: String::new(),
        }
    }

    /// `action` was done; `secret` says whether it typed into such a field.
    pub fn done(&mut self, action: &Action, secret: bool) {
        self.run = if secret {
            let there = typed(std::mem::take(&mut self.run), action);
            there.into_iter().last().unwrap_or_default()
        } else {
            String::new()
        };
    }

    /// `text` with their lengths in their place.
    pub fn masked(&self, text: &str) -> String {
        if self.texts.is_empty() {
            return text.to_owned();
        }
        let secrets: Vec<Secret> = self.texts.iter().map(|(t, _)| Secret::of(t)).collect();
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while at < chars.len() {
            match secrets.iter().find_map(|s| Some((s, s.ends(&chars, at)?))) {
                Some((secret, end)) => {
                    if chars[at] == CUT {
                        out.push(CUT);
                    }
                    out += &secret.instead;
                    at = end;
                }
                None => {
                    out.push(chars[at]);
                    at += 1;
                }
            }
        }
        out
    }

    /// Whether one of them is in `text`.
    pub fn are_in(&self, text: &str) -> bool {
        self.masked(text) != text
    }

    /// Whether `action` spells one of them key by key.
    pub fn spelt_by(&self, action: &Action) -> bool {
        matches!(action, Action::Key { .. })
            && typed(String::new(), action).iter().any(|t| self.are_in(t))
    }

    /// A step, or what came of a request, without them.
    pub fn without(&self, told: &Value) -> Value {
        match told {
            Value::String(text) => json!(self.masked(text)),
            Value::Array(list) => list.iter().map(|v| self.without(v)).collect(),
            Value::Object(map) => map
                .iter()
                .map(|(name, value)| {
                    // Which action it was, a word of the program's own.
                    let kept = name == "action" && value.is_string();
                    let value = if kept {
                        value.clone()
                    } else {
                        self.without(value)
                    };
                    (name.clone(), value)
                })
                .collect(),
            other => other.clone(),
        }
    }
}

/// A text to find, in each way it is written.
struct Secret {
    written: Vec<Vec<char>>,
    instead: String,
}

impl Secret {
    fn of(text: &str) -> Secret {
        let quoted = |quoted: String| quoted[1..quoted.len() - 1].to_owned();
        let mut written = vec![
            text.to_owned(),
            quoted(json!(text).to_string()),
            quoted(format!("{text:?}")),
            visible(text),
            text.replace('\t', " ⇥ "),
            text.replace('\t', "⇥"),
        ];
        written.sort();
        written.dedup();
        Secret {
            written: written.iter().map(|w| w.chars().collect()).collect(),
            instead: format!("({} characters, hidden)", text.chars().count()),
        }
    }

    /// Where it ends in `text`, if it begins at `at`.
    fn ends(&self, text: &[char], at: usize) -> Option<usize> {
        self.written.iter().find_map(|w| ends(w, text, at))
    }
}

/// Where `secret` ends in `text`, if it begins at `at`, or its end does behind a `…` there. A line
/// may be broken in it, as a terminal's is, or cut off after its beginning.
fn ends(secret: &[char], text: &[char], at: usize) -> Option<usize> {
    if text[at] == CUT {
        return (1..=secret.len().checked_sub(PART)?)
            .find_map(|from| matched(&secret[from..], text, at + 1).filter(|(_, all)| *all))
            .map(|(end, _)| end);
    }
    let (end, all) = matched(secret, text, at)?;
    let in_a_word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
    let within = in_a_word(at.checked_sub(1).and_then(|i| text.get(i))) || in_a_word(text.get(end));
    (!all || secret.len() >= PART || !within).then_some(end)
}

/// Where `text` stops being `secret` from `at` on, and whether that is all of it: otherwise it is
/// cut off there.
fn matched(secret: &[char], text: &[char], at: usize) -> Option<(usize, bool)> {
    let mut here = at;
    for (i, wanted) in secret.iter().enumerate() {
        while i > 0 && text.get(here) == Some(&'\n') && *wanted != '\n' {
            here += 1;
        }
        match text.get(here) {
            Some(c) if c == wanted => here += 1,
            Some(&CUT) if i >= PART => return Some((here, false)),
            _ => return None,
        }
    }
    Some((here, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Action {
        Action::Type { text: text.into() }
    }

    fn keys(combos: &[&str]) -> Action {
        Action::Key {
            combos: combos.iter().map(|c| (*c).into()).collect(),
        }
    }

    fn after(actions: &[Action]) -> Secrets {
        let mut secrets = Secrets::default();
        for action in actions {
            secrets.judged(action, true);
            secrets.done(action, true);
        }
        secrets
    }

    #[test]
    fn a_text_for_a_password_field_is_hidden_wherever_it_comes_up() {
        let secrets = after(&[text("hunter2\n")]);
        for (told, shown) in [
            ("$ hunter2", "$ (7 characters, hidden)"),
            (
                "mysql -phunter2 -u x",
                "mysql -p(7 characters, hidden) -u x",
            ),
            // Where a terminal breaks the line, and where it is cut off.
            ("$ echo hun\nter2", "$ echo (7 characters, hidden)"),
            (
                "the line is now “$ hunt…”",
                "the line is now “$ (7 characters, hidden)…”",
            ),
            ("it was “…ter2; ls”", "it was “…(7 characters, hidden); ls”"),
            ("hunting", "hunting"),
            ("$ hun…", "$ hun…"),
        ] {
            assert_eq!(secrets.masked(told), shown);
            assert_eq!(secrets.are_in(told), told != shown);
        }
        assert_eq!(Secrets::default().masked("hunter2"), "hunter2");
        assert!(!format!("{secrets:?}").contains("hunter2"));
        // As it is quoted, or shown with what can't be seen.
        let odd = after(&[text("a\"b\\c\td\u{200b}")]);
        for told in [
            json!("a\"b\\c\td\u{200b}").to_string(),
            format!("{:?}", "a\"b\\c\td\u{200b}"),
            visible("a\"b\\c\td\u{200b}"),
            "Typed “a\"b\\c\td\u{200b}”".to_owned(),
        ] {
            assert!(
                odd.masked(&told).contains("(8 characters, hidden)"),
                "{told}"
            );
        }
    }

    #[test]
    fn it_is_known_as_it_was_typed_in_parts() {
        let shown = "$ (7 characters, hidden)";
        assert_eq!(
            after(&[text("hunt"), text("er2")]).masked("$ hunter2"),
            shown
        );
        let letters = ["h", "u", "n", "x", "backspace", "t", "e", "r", "2", "enter"];
        assert_eq!(after(&[keys(&letters)]).masked("$ hunter2"), shown);
        let one_by_one: Vec<Action> = letters.iter().map(|k| keys(&[k])).collect();
        assert_eq!(after(&one_by_one).masked("$ hunter2"), shown);
        // What a refused text went on with was for something else.
        let refused = after(&[text("hunter2\nmake\n")]);
        assert!(refused.are_in("hunter2") && !refused.are_in("make"));
        // Enter ended it, or something else was done: what comes then is another one.
        let twice = after(&[text("hunter2\n"), text("swordfish")]);
        assert_eq!(
            twice.masked("hunter2 swordfish"),
            "(7 characters, hidden) (9 characters, hidden)"
        );
        // Asked for again, and spelt somewhere else.
        assert!(twice.spelt_by(&keys(&["h", "u", "n", "t", "e", "r", "2"])));
        assert!(!twice.spelt_by(&text("hunter2")));
    }

    #[test]
    fn a_short_one_is_hidden_only_by_itself() {
        let pin = after(&[text("123")]);
        assert_eq!(pin.masked("$ 123"), "$ (3 characters, hidden)");
        assert_eq!(pin.masked("Clicked at 1234, 5"), "Clicked at 1234, 5");
        assert_eq!(after(&[text("ab")]).masked("ab"), "ab");
    }

    #[test]
    fn what_only_may_be_a_password_is_told_apart() {
        let mut secrets = Secrets::default();
        secrets.judged(&text("alice"), false);
        assert!(secrets.are_in("ssh alice@example.org"));
        assert!(!secrets.certain().are_in("ssh alice@example.org"));
        // Typed into a password field too, it is one.
        secrets.judged(&text("alice"), true);
        secrets.judged(&text("alice"), false);
        assert!(secrets.certain().are_in("ssh alice@example.org"));
    }

    #[test]
    fn a_step_keeps_its_shape() {
        let secrets = after(&[text("type")]);
        let step = json!({
            "action": { "action": "type", "text": "type" },
            "result": { "chars": 4, "titles": ["my type"] },
            "said": "Typed “type”",
        });
        assert_eq!(
            secrets.without(&step),
            json!({
                "action": { "action": "type", "text": "(4 characters, hidden)" },
                "result": { "chars": 4, "titles": ["my (4 characters, hidden)"] },
                "said": "Typed “(4 characters, hidden)”",
            })
        );
    }
}
