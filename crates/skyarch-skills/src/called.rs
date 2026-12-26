//! Skills called by name in what a person writes: `/morning-routine`, with other words before and after it.
//!
//! Only a whole word that is a skill's ID after its slash calls one, so a path, a web address and another
//! program's own command stay what they are.

use std::ops::Range;

/// A skill's name in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Called {
    /// Where it is, with its slash, in bytes.
    pub at: Range<usize>,
    /// The skill's ID, as it is written in the list of skills.
    pub id: String,
}

fn may_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')
}

/// The words of `text` that begin with a slash, where they begin, without it.
fn after_slashes(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut end = 0;
    text.split_whitespace().filter_map(move |word| {
        let at = end + text[end..].find(word)?;
        end = at + word.len();
        Some((at, word.strip_prefix('/')?))
    })
}

/// The skills of `ids` that `text` calls, in its order. Large and small letters are alike, and a comma or full
/// stop after the name isn't of it.
pub fn called<'a>(text: &str, ids: impl Iterator<Item = &'a str> + Clone) -> Vec<Called> {
    let find = |name: &str| ids.clone().find(|id| id.eq_ignore_ascii_case(name));
    let calls = after_slashes(text).filter_map(|(at, word)| {
        // An ID may end in what else ends a sentence.
        let bare = word.trim_end_matches(|c: char| !c.is_alphanumeric());
        let (name, id) = [word, bare]
            .into_iter()
            .find_map(|name| Some((name, find(name)?)))?;
        Some(Called {
            at: at..at + 1 + name.len(),
            id: id.to_owned(),
        })
    });
    calls.collect()
}

/// The word that may become a skill's name while the cursor is in it, `cursor` bytes into `text`: where all of
/// it is, with its slash. What is before the cursor is what was typed of it.
pub fn typing(text: &str, cursor: usize) -> Option<Range<usize>> {
    let before = text.get(..cursor)?;
    let begins = before
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(at, space)| at + space.len_utf8());
    let word = text[begins..].split(char::is_whitespace).next()?;
    let name = word.strip_prefix('/')?;
    (cursor > begins && name.chars().all(may_name)).then(|| begins..begins + word.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: [&str; 3] = ["morning-routine", "focus", "org.gnome.Evolution"];

    fn names(text: &str) -> Vec<(&str, String)> {
        let calls = called(text, IDS.into_iter());
        calls.into_iter().map(|c| (&text[c.at], c.id)).collect()
    }

    #[test]
    fn a_whole_word_calls_a_skill_with_words_around_it() {
        let one = |at| vec![(at, "morning-routine".to_owned())];
        for text in [
            "/morning-routine",
            "please /morning-routine only the news",
            "é\u{a0}/morning-routine, only the news",
            "do /morning-routine.",
        ] {
            assert_eq!(names(text), one("/morning-routine"), "{text}");
        }
        assert_eq!(names("/Morning-Routine"), one("/Morning-Routine"));
        let two = names("/focus then /org.gnome.Evolution, /focus");
        let two: Vec<&str> = two.iter().map(|(at, _)| *at).collect();
        assert_eq!(two, ["/focus", "/org.gnome.Evolution", "/focus"]);
    }

    #[test]
    fn a_path_an_address_and_an_unknown_name_call_none() {
        for text in [
            "",
            "/",
            "/focu",
            "/focused",
            "/focus/notes.md",
            "~/focus",
            "look in /usr/bin/focus",
            "https://example.com/focus",
            "and/focus",
            "//focus",
            "focus",
            "/compact",
        ] {
            assert_eq!(names(text), [], "{text}");
        }
    }

    #[test]
    fn a_slash_begins_a_name_at_the_start_or_after_a_space() {
        let typed = |text: &str| {
            let cursor = text.find('|').unwrap();
            let text = text.replace('|', "");
            typing(&text, cursor).map(|at| text[at].to_owned())
        };
        for (text, word) in [
            ("/|", "/"),
            ("/mor|", "/mor"),
            ("please /mor| only", "/mor"),
            ("ü /mo|rning", "/morning"),
            ("a  /|", "/"),
        ] {
            assert_eq!(typed(text).as_deref(), Some(word), "{text}");
        }
        for text in [
            "|",
            "|/mor",
            "/morning |",
            "/usr/|",
            "and/|",
            "http://|",
            "a / b|",
        ] {
            assert_eq!(typed(text), None, "{text}");
        }
    }
}
