//! Loose matching for search fields that people read before they choose: the letters of a query
//! in order, not necessarily side by side, so `vsc` finds "Visual Studio Code" and `firefx`
//! finds "Firefox". The first letter has to start a word, so a query doesn't match letters
//! scattered through the middle of names.
//!
//! The best placement of the letters wins: on word starts and side by side, the way people
//! shorten names, rather than the first place each letter appears (`vsc` marks the S of
//! "Studio", not the s of "Visual").

/// A letter on the start of a word.
const WORD_START: i32 = 8;
/// A letter right after the one before it.
const NEXT: i32 = 4;
/// Any other letter.
const LETTER: i32 = 1;

/// Where `query`'s letters fall in `text`, in order, at their best placement: how good it is
/// (higher is better, at most [`most`]) and the matched letters as byte ranges of `text`, the
/// letters side by side merged. `None` when the letters aren't all there in order, or the first
/// doesn't start a word. Case is ignored, and so is whitespace in `query`.
pub fn locate(text: &str, query: &str) -> Option<(i32, Vec<(usize, usize)>)> {
    let query: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(lower)
        .collect();
    if query.is_empty() {
        return None;
    }
    let letters: Vec<(usize, char)> = text.char_indices().collect();
    let n = letters.len();
    let starts: Vec<bool> = (0..n)
        .map(|i| {
            let this = letters[i].1;
            match i.checked_sub(1).map(|b| letters[b].1) {
                None => this.is_alphanumeric(),
                Some(before) => {
                    this.is_alphanumeric()
                        && (!before.is_alphanumeric()
                            || (before.is_lowercase() && this.is_uppercase())
                            || (before.is_alphabetic() && this.is_numeric()))
                }
            }
        })
        .collect();
    let text: Vec<char> = letters.iter().map(|&(_, c)| lower(c)).collect();

    // best[j][i]: the best score with query letter j on text letter i, the ones before it
    // placed somewhere before i; from[j][i] is where letter j - 1 went.
    const NONE: i32 = i32::MIN;
    let mut best = vec![vec![NONE; n]; query.len()];
    let mut from = vec![vec![0usize; n]; query.len()];
    for i in 0..n {
        if text[i] == query[0] && starts[i] {
            best[0][i] = WORD_START;
        }
    }
    for j in 1..query.len() {
        // The best placement of letter j - 1 strictly before i - 1, and where.
        let mut earlier: Option<(i32, usize)> = None;
        for i in 1..n {
            if i >= 2 && best[j - 1][i - 2] != NONE {
                let candidate = best[j - 1][i - 2];
                if earlier.is_none_or(|(score, _)| candidate > score) {
                    earlier = Some((candidate, i - 2));
                }
            }
            if text[i] != query[j] {
                continue;
            }
            let base = if starts[i] { WORD_START } else { LETTER };
            let mut here: Option<(i32, usize)> = earlier.map(|(score, at)| (score + base, at));
            if best[j - 1][i - 1] != NONE {
                let next = best[j - 1][i - 1] + base.max(NEXT);
                if here.is_none_or(|(score, _)| next >= score) {
                    here = Some((next, i - 1));
                }
            }
            if let Some((score, at)) = here {
                best[j][i] = score;
                from[j][i] = at;
            }
        }
    }

    let last = query.len() - 1;
    let (score, mut at) = (0..n)
        .filter(|&i| best[last][i] != NONE)
        .map(|i| (best[last][i], i))
        .max_by_key(|&(score, i)| (score, std::cmp::Reverse(i)))?;
    let mut placed = vec![0usize; query.len()];
    for j in (0..query.len()).rev() {
        placed[j] = at;
        at = from[j][at];
    }
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for i in placed {
        let (start, letter) = letters[i];
        let end = start + letter.len_utf8();
        match ranges.last_mut() {
            Some(last) if last.1 == start => last.1 = end,
            _ => ranges.push((start, end)),
        }
    }
    Some((score, ranges))
}

/// The best score [`locate`] can give `query`: every letter on the start of a word.
pub fn most(query: &str) -> i32 {
    WORD_START * query.chars().filter(|c| !c.is_whitespace()).count() as i32
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

#[cfg(test)]
mod tests {
    use super::{locate, most};

    fn marked(text: &str, query: &str) -> Option<String> {
        let (_, ranges) = locate(text, query)?;
        Some(
            ranges
                .iter()
                .map(|&(a, b)| &text[a..b])
                .collect::<Vec<_>>()
                .join("|"),
        )
    }

    #[test]
    fn letters_in_order_from_a_word_start() {
        assert_eq!(
            marked("Visual Studio Code", "vsc").as_deref(),
            Some("V|S|C")
        );
        assert_eq!(marked("Firefox", "firefx").as_deref(), Some("Firef|x"));
        assert_eq!(marked("Firefox", "frfx").as_deref(), Some("F|r|f|x"));
        assert_eq!(
            marked("GNU Image Manipulation Program", "gimp").as_deref(),
            Some("G|I|M|P")
        );
        assert!(locate("Visual Studio Code", "vis code").is_some());
        assert_eq!(
            marked("LibreOffice Writer", "low").as_deref(),
            Some("L|O|W")
        );
    }

    #[test]
    fn no_match_out_of_order_or_mid_word() {
        assert!(locate("Firefox", "fierfox").is_none());
        assert!(locate("Firefox", "refox").is_none());
        assert!(locate("Firefox", "").is_none());
        assert!(locate("", "f").is_none());
    }

    #[test]
    fn word_starts_and_runs_score_higher() {
        let score = |text, query| locate(text, query).unwrap().0;
        assert!(score("Visual Studio Code", "vsc") > score("Visible Scanner", "vsc"));
        assert!(score("Firefox", "fire") > score("Firefox", "frfx"));
        assert_eq!(score("Visual Studio Code", "vsc"), most("vsc"));
    }
}
