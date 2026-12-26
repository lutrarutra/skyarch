//! What a search in a long list finds, best first, and which of it Enter takes.

/// The names found: their positions, and which of these is marked, the one Enter takes.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub at: Vec<usize>,
    pub marked: Option<usize>,
}

/// Those of `names` that have `typed` in them, whatever the case and the accents: the name itself
/// first, then those that begin with it, those with a word that does, and the rest, each in the
/// order of `names`. The first is marked. With nothing typed it's all of them, and `chosen` is
/// marked. All are taken with their accents apart (Unicode's NFKD).
pub fn find<'n>(
    typed: &str,
    names: impl IntoIterator<Item = &'n str>,
    chosen: Option<usize>,
) -> Found {
    let typed = plain(typed.trim());
    if typed.is_empty() {
        let at: Vec<usize> = names.into_iter().enumerate().map(|(at, _)| at).collect();
        let marked = chosen.filter(|chosen| *chosen < at.len());
        return Found { at, marked };
    }
    let mut found: Vec<(u8, usize)> = names
        .into_iter()
        .enumerate()
        .filter_map(|(at, name)| Some((rank(&typed, &plain(name))?, at)))
        .collect();
    found.sort_unstable();
    let at: Vec<usize> = found.into_iter().map(|(_, at)| at).collect();
    let marked = (!at.is_empty()).then_some(0);
    Found { at, marked }
}

/// In small letters without accents, as somebody without those keys types it.
fn plain(text: &str) -> String {
    let accent = |sign: &char| ('\u{300}'..='\u{36f}').contains(sign);
    let mut plain = String::with_capacity(text.len());
    for sign in text.chars().filter(|sign| !accent(sign)) {
        // These aren't a letter and an accent to Unicode.
        match sign {
            'ø' | 'Ø' => plain.push('o'),
            'ł' | 'Ł' => plain.push('l'),
            'đ' | 'Đ' => plain.push('d'),
            'ı' => plain.push('i'),
            'æ' | 'Æ' => plain.push_str("ae"),
            'ß' => plain.push_str("ss"),
            _ => plain.extend(sign.to_lowercase().filter(|sign| !accent(sign))),
        }
    }
    plain
}

/// How well `name` answers to `typed`, best least; None when it doesn't. Both [`plain`].
fn rank(typed: &str, name: &str) -> Option<u8> {
    if name == typed {
        return Some(0);
    }
    let begins_a_word = |(at, _): (usize, &str)| {
        let before = name[..at].chars().next_back();
        before.is_none_or(|before| !before.is_alphanumeric())
    };
    if name.starts_with(typed) {
        Some(1)
    } else if name.match_indices(typed).any(begins_a_word) {
        Some(2)
    } else {
        name.contains(typed).then_some(3)
    }
}

/// Which one is marked after another was chosen from outside while the list is open, where `before`
/// and `now` are where those two are listed: the mark goes along unless the person typed something or
/// moved it.
pub fn follow(
    marked: Option<usize>,
    typed: &str,
    before: Option<usize>,
    now: Option<usize>,
) -> Option<usize> {
    if typed.trim().is_empty() && marked == before {
        now
    } else {
        marked
    }
}

/// Which of `count` an arrow key marks after `marked`; it stops at both ends.
pub fn next(marked: Option<usize>, count: usize, down: bool) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match (marked, down) {
        (Some(at), true) => (at + 1).min(last),
        (Some(at), false) => at.saturating_sub(1),
        (None, true) => 0,
        (None, false) => last,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUTS: [&str; 7] = [
        "Belarusian",
        "English (US)",
        "Kazakh (with Russian)",
        "Russian (phonetic)",
        "Russian",
        "Belarusian (Russian)",
        "Ukrainian",
    ];

    fn found(typed: &str) -> Vec<&'static str> {
        let found = find(typed, LAYOUTS, Some(1));
        found.at.into_iter().map(|at| LAYOUTS[at]).collect()
    }

    /// What Enter takes.
    fn taken(typed: &str) -> Option<&'static str> {
        let Found { at, marked } = find(typed, LAYOUTS, Some(1));
        Some(LAYOUTS[at[marked?]])
    }

    #[test]
    fn names_that_begin_with_it_come_first() {
        assert_eq!(
            found("russian"),
            [
                "Russian",
                "Russian (phonetic)",
                "Kazakh (with Russian)",
                "Belarusian (Russian)",
            ]
        );
        // Within a word last, in the list's order.
        assert_eq!(
            found("rus"),
            [
                "Russian (phonetic)",
                "Russian",
                "Kazakh (with Russian)",
                "Belarusian (Russian)",
                "Belarusian",
            ]
        );
        assert_eq!(found("(us"), ["English (US)"]);
        assert!(found("klingon").is_empty());
    }

    #[test]
    fn accents_need_not_be_typed_but_may_be() {
        // With their accents apart, as they come here.
        let names = [
            "Zu\u{308}rich",
            "O\u{308}REBRO",
            "Norwegian Bokma\u{30a}l",
            "Đurđevac",
            "I\u{307}stanbul",
        ];
        for (typed, at) in [
            ("zurich", 0),
            ("zu\u{308}rich", 0),
            ("ore", 1),
            ("bokmal", 2),
            ("BOKMA\u{30a}L", 2),
            ("djur", 9),
            ("durd", 3),
            ("istanbul", 4),
        ] {
            let found = find(typed, names, None).at;
            assert_eq!(found, if at < 9 { vec![at] } else { vec![] }, "{typed}");
        }
    }

    #[test]
    fn the_mark_goes_along_with_the_one_chosen() {
        // Untouched: Enter mustn't take the old one.
        assert_eq!(follow(Some(1), "", Some(1), Some(4)), Some(4));
        assert_eq!(follow(None, "", None, Some(4)), Some(4));
        // The person is at another, or searches.
        assert_eq!(follow(Some(2), "", Some(1), Some(4)), Some(2));
        assert_eq!(follow(Some(0), "russian", Some(0), None), Some(0));
    }

    #[test]
    fn enter_takes_the_first_found_or_leaves_the_one_chosen() {
        assert_eq!(taken("russian"), Some("Russian"));
        assert_eq!(taken(" UKR "), Some("Ukrainian"));
        assert_eq!(taken("klingon"), None);
        // Nothing typed: the list opens at what is chosen, and Enter leaves it.
        assert_eq!(taken(""), Some("English (US)"));
        assert_eq!(find("", LAYOUTS, Some(1)).at.len(), LAYOUTS.len());
        assert_eq!(find("", LAYOUTS, None).marked, None);
        assert_eq!(find("", LAYOUTS, Some(99)).marked, None);
    }

    #[test]
    fn the_arrow_keys_stop_at_the_ends() {
        assert_eq!(next(None, 0, true), None);
        assert_eq!(next(None, 3, true), Some(0));
        assert_eq!(next(None, 3, false), Some(2));
        assert_eq!(next(Some(1), 3, true), Some(2));
        assert_eq!(next(Some(2), 3, true), Some(2));
        assert_eq!(next(Some(0), 3, false), Some(0));
    }
}
