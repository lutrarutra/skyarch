//! Finds what is meant among what this computer has: a model, a set of icons, an app, a city. People say names in
//! part, and dictation writes them as they sound ("cloud" for Claude), so the words are compared, not the letters. Where
//! several fit, none is taken: the answer names them, and the agent asks.

use crate::desktop::Error;

/// How many are named where it isn't clear which one is meant.
const TOLD: usize = 8;

/// One of several.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct One {
    /// What the setting takes.
    pub id: String,
    /// What people call it.
    pub name: String,
}

impl One {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> One {
        One {
            id: id.into(),
            name: name.into(),
        }
    }
}

/// The words of `text`, lowercase; `5.6` is one, and so is the `5-6` of an ID.
pub fn words(text: &str) -> Vec<String> {
    let apart = |c: char| !(c.is_alphanumeric() || c == '.');
    let mut words: Vec<String> = Vec::new();
    for word in text.split(apart) {
        let word = word.trim_matches('.').to_lowercase();
        if word.is_empty() {
            continue;
        }
        let number = |word: &str| word.len() < 3 && word.chars().all(|c| c.is_ascii_digit());
        match words.last_mut() {
            Some(last) if number(last) && number(&word) => *last = format!("{last}.{word}"),
            _ => words.push(word),
        }
    }
    words
}

/// Whether two words sound the same, more or less: `cloud` and `claude`, `sonet` and `sonnet`. Short ones and
/// numbers have to be the same.
pub fn near(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    // The version may be left out: "qwen" is "qwen4".
    let versioned = |long: &str, short: &str| {
        let version = long.strip_prefix(short).unwrap_or_default();
        short.len() > 2
            && short.chars().all(char::is_alphabetic)
            && version.starts_with(|c: char| c.is_ascii_digit())
    };
    if versioned(a, b) || versioned(b, a) {
        return true;
    }
    let digits = |word: &str| word.chars().any(|c| c.is_ascii_digit());
    let shortest = a.chars().count().min(b.chars().count());
    if digits(a) || digits(b) || shortest < 4 || a.chars().next() != b.chars().next() {
        return false;
    }
    distance(a, b) <= if shortest < 5 { 1 } else { 2 }
}

/// How many letters are put in, left out or changed to come from one to the other.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, from) in a.chars().enumerate() {
        let mut before = std::mem::replace(&mut row[0], i + 1);
        for (j, to) in b.iter().enumerate() {
            let changed = before + usize::from(from != *to);
            before = row[j + 1];
            row[j + 1] = changed.min(before + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// Those that have every word of `said`: by the same words, or, where none has, by words that sound like them.
pub fn fitting<'a, T>(said: &[String], all: &'a [T], of: impl Fn(&T) -> Vec<String>) -> Vec<&'a T> {
    let by = |same: fn(&str, &str) -> bool| -> Vec<&T> {
        let has = |words: &[String], word: &String| words.iter().any(|w| same(w, word));
        let fits = |one: &&T| {
            let words = of(one);
            said.iter().all(|word| has(&words, word))
        };
        all.iter().filter(fits).collect()
    };
    if said.is_empty() {
        return Vec::new();
    }
    let same = by(|a, b| a == b);
    if same.is_empty() { by(near) } else { same }
}

/// The one of `all` that `said` means. `what` is what they are, for the answer where it isn't clear.
pub fn one<'a>(what: &str, said: &str, all: &'a [One]) -> Result<&'a One, Error> {
    let said = said.trim();
    let is = |one: &&One| {
        // What stands behind a name in brackets says more about it.
        let name = one.name.split(" (").next().unwrap_or_default();
        [&one.id, &one.name, name]
            .iter()
            .any(|its| its.eq_ignore_ascii_case(said))
    };
    if let Some(one) = all.iter().find(is) {
        return Ok(one);
    }
    let fit = fitting(&words(said), all, |one| {
        words(&format!("{} {}", one.name, one.id))
    });
    match fit[..] {
        [one] => Ok(one),
        [] => Err(format!(
            "there is no {what} {said:?}. There are: {}",
            told(all.iter())
        )
        .into()),
        _ => Err(unclear(said, &told(fit.iter().copied()))),
    }
}

/// Several fit.
pub fn unclear(said: &str, told: &str) -> Error {
    format!("{said:?} can be several: {told}. Ask the person which one they mean").into()
}

/// The names of `all`, the first few of them.
pub fn told<'a>(all: impl ExactSizeIterator<Item = &'a One>) -> String {
    let more = all.len().saturating_sub(TOLD);
    let mut names: Vec<String> = all.take(TOLD).map(|one| one.name.clone()).collect();
    if names.is_empty() {
        return "none".into();
    }
    if more > 0 {
        names.push(format!("{more} more"));
    }
    names.join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_heard_as_they_sound() {
        assert!(near("cloud", "claude"));
        assert!(near("sonet", "sonnet"));
        assert!(near("qwen4", "qwen"));
        assert!(!near("5.6", "5.5"));
        assert!(!near("low", "slow"));
        assert!(!near("opus", "open"));
        assert_eq!(words("claude-opus-5-6"), ["claude", "opus", "5.6"]);
        assert_eq!(words("Cloud 5.6."), ["cloud", "5.6"]);
    }

    #[test]
    fn one_is_taken_only_where_it_is_clear() {
        let all = [
            One::new("Europe/London", "London, Britain (UK)"),
            One::new("America/New_York", "New York, United States"),
            One::new("America/Kentucky/Louisville", "Louisville, United States"),
        ];
        assert_eq!(
            one("city", "new york", &all).unwrap().id,
            "America/New_York"
        );
        assert_eq!(
            one("city", "Europe/London", &all).unwrap().id,
            "Europe/London"
        );
        let several = one("city", "United States", &all).unwrap_err().to_string();
        assert!(
            several.contains("New York") && several.contains("Ask"),
            "{several}"
        );
        assert!(one("city", "Atlantis", &all).is_err());
    }
}
