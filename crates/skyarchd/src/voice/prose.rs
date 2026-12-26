//! What of an answer is read out: its sentences, without the marks of Markdown, and without what is
//! for the eyes (code, tables, addresses, long paths). A long answer ends early. The whole of it is on
//! the screen.

/// How much is said of an answer at most, in characters: about 25 s.
const LONGEST: usize = 400;
/// The longest word that is one.
const WORD: usize = 28;

const REST: &str = "The rest is on the screen.";
const ALL: &str = "The answer is on the screen.";

/// What is said of `answer`.
pub fn spoken(answer: &str) -> String {
    let (lines, mut left_out) = lines(answer);
    let mut said = String::new();
    let mut length = 0;
    for sentence in lines.iter().flat_map(|line| sentences(line)) {
        let (words, whole) = words(sentence);
        left_out |= !whole;
        if !words.chars().any(char::is_alphanumeric) {
            continue;
        }
        let long = words.chars().count();
        if length + long > LONGEST {
            left_out = true;
            if said.is_empty() {
                said = cut(&words);
            }
            break;
        }
        if !said.is_empty() {
            said.push(' ');
        }
        said.push_str(&words);
        length += long + 1;
    }
    match (said.is_empty(), left_out) {
        (true, _) => ALL.into(),
        (false, true) => format!("{said} {REST}"),
        (false, false) => said,
    }
}

/// The first words of `request`, to say which one is meant.
pub fn title(request: &str) -> String {
    let (words, _) = words(request.lines().next().unwrap_or_default());
    let mut first: Vec<&str> = words.split_whitespace().collect();
    let more = first.len() > 8;
    first.truncate(if more { 6 } else { 8 });
    let first = first.join(" ");
    let first = first.trim_end_matches(|c: char| !c.is_alphanumeric());
    if first.is_empty() {
        "another request".into()
    } else if more {
        format!("{first}, and so on")
    } else {
        first.into()
    }
}

/// The lines to read, each ending as a sentence does, without the marks at their beginning; and whether
/// something isn't among them.
fn lines(answer: &str) -> (Vec<String>, bool) {
    let mut lines: Vec<String> = Vec::new();
    let mut left_out = false;
    let mut fence: Option<&str> = None;
    // Whether the line before goes on with this one.
    let mut open = false;
    for line in answer.lines() {
        let text = line.trim_matches(|c: char| c.is_whitespace() || is_picture(c));
        let mark = ["```", "~~~"].into_iter().find(|m| text.starts_with(m));
        if let Some(end) = fence {
            if mark == Some(end) {
                fence = None;
            }
            continue;
        }
        if mark.is_some() {
            (fence, left_out, open) = (mark, true, false);
            continue;
        }
        let rule = text.len() > 2 && text.chars().all(|c| "-*_= ".contains(c));
        if text.is_empty() || rule {
            open = false;
            continue;
        }
        // A table's row, or code set in by four spaces (which a list's text may be, too).
        let code = !open && line.starts_with("    ") && !starts_item(text);
        if text.starts_with('|') || text.matches(" | ").count() > 1 || code {
            (left_out, open) = (true, false);
            continue;
        }
        let begins = starts_item(text) || text.starts_with('#');
        let text = text.trim_start_matches(['#', '>', ' ']);
        let text = item(text).unwrap_or(text);
        let text = ["[ ] ", "[x] ", "[X] "]
            .iter()
            .find_map(|b| text.strip_prefix(b))
            .unwrap_or(text);
        match lines.last_mut() {
            Some(last) if open && !begins => {
                last.push(' ');
                last.push_str(text);
            }
            _ => lines.push(text.into()),
        }
        open = !line.trim_start().starts_with('#');
    }
    for line in &mut lines {
        let bare = line.trim_end_matches(['*', '_', '`', ')', '"', '”', ' ']);
        match bare.chars().last() {
            Some('.' | '!' | '?' | '…') => {}
            // What it announces follows, or was left out.
            Some(':' | ',' | ';') => {
                line.truncate(bare.len() - 1);
                line.push('.');
            }
            _ => line.push('.'),
        }
    }
    (lines, left_out)
}

fn starts_item(text: &str) -> bool {
    item(text).is_some()
}

/// What follows the mark of a list's item (`- `, `2. `).
fn item(text: &str) -> Option<&str> {
    for mark in ["- ", "* ", "+ ", "• "] {
        if let Some(rest) = text.strip_prefix(mark) {
            return Some(rest.trim_start());
        }
    }
    let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
    let digits = text.len() - rest.len();
    let rest = rest
        .strip_prefix(". ")
        .or_else(|| rest.strip_prefix(") "))?;
    (1..4).contains(&digits).then_some(rest.trim_start())
}

/// The sentences of `line`. A point in a number, a name or an abbreviation ends none.
fn sentences(line: &str) -> Vec<&str> {
    const SHORT: [&str; 11] = [
        "e.g", "i.e", "mr", "mrs", "ms", "dr", "st", "vs", "etc", "approx", "ca",
    ];
    let mut found = Vec::new();
    let mut from = 0;
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let ends = matches!(c, '.' | '!' | '?' | '…');
        let next = chars.peek().map(|(_, c)| *c);
        if !ends || next.is_some_and(|c| !c.is_whitespace()) {
            continue;
        }
        let before = line[from..at].split_whitespace().last().unwrap_or_default();
        let before = before.trim_start_matches(['(', '"', '“']).to_lowercase();
        // An initial: "J. Smith".
        let short = SHORT.contains(&before.as_str()) || (before.len() == 1 && before != "i");
        if c == '.' && next.is_some() && short {
            continue;
        }
        let end = at + c.len_utf8();
        found.push(line[from..end].trim());
        from = end;
    }
    found.push(line[from..].trim());
    found.retain(|s| !s.is_empty());
    found
}

/// The words of `sentence` as they are said, and whether that is all of it.
fn words(sentence: &str) -> (String, bool) {
    let (text, mut whole) = marks_off(sentence);
    let mut said: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let inner = word.trim_matches(|c: char| "([{\"“”‘’'<>,;:!?…)]}".contains(c));
        let inner = inner.trim_end_matches('.');
        let instead = match kind(inner) {
            Kind::Word => None,
            Kind::Address => Some("a link".to_owned()),
            Kind::Path => {
                let name = inner.trim_end_matches('/').rsplit('/').next();
                let name = name.filter(|n| n.chars().any(char::is_alphanumeric) && n.len() <= WORD);
                Some(name.unwrap_or("a folder").to_owned())
            }
            Kind::Code => Some("a code".to_owned()),
            Kind::Nothing => {
                // A dash between two parts of a sentence is a pause.
                if let Some(last) = said.last_mut()
                    && last.ends_with(char::is_alphanumeric)
                    && matches!(word, "-" | "–" | "—")
                {
                    last.push(',');
                }
                continue;
            }
        };
        match instead {
            None => said.push(word.replace("—", ", ")),
            Some(instead) => {
                whole &= instead != "a link" && instead != "a code";
                said.push(word.replace(inner, &instead));
            }
        }
    }
    // Two in a row are one.
    said.dedup_by(|a, b| a.starts_with("a link") && b.starts_with("a link"));
    (said.join(" "), whole)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Word,
    Address,
    Path,
    /// Nobody can say it: a checksum, a number of a build.
    Code,
    Nothing,
}

fn kind(word: &str) -> Kind {
    if !word
        .chars()
        .any(|c| c.is_alphanumeric() || "€$£¥%°".contains(c))
    {
        return Kind::Nothing;
    }
    let lower = word.to_lowercase();
    if lower.contains("://") || lower.starts_with("www.") || lower.starts_with("mailto:") {
        return Kind::Address;
    }
    // And not "and/or", or "24/7".
    let slashes = word.matches('/').count();
    if slashes > 1 || word.starts_with('/') || word.starts_with("~/") || word.starts_with("./") {
        return Kind::Path;
    }
    let digits = word.chars().filter(char::is_ascii_digit).count();
    let letters = word.chars().filter(|c| c.is_alphabetic()).count();
    let mixed = digits > 2 && letters > 2 && word.len() > 11 && !is_file(word);
    if mixed || (word.chars().count() > WORD && !word.contains('-')) {
        return Kind::Code;
    }
    Kind::Word
}

/// Whether `word` ends as the name of a file does: "report2026v3.pdf".
fn is_file(word: &str) -> bool {
    word.rsplit_once('.').is_some_and(|(stem, kind)| {
        !stem.is_empty()
            && kind.len() < 5
            && kind.starts_with(|c: char| c.is_ascii_alphabetic())
            && kind.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

/// `text` without the marks of Markdown, and whether nothing but those is missing.
fn marks_off(text: &str) -> (String, bool) {
    let mut out = String::new();
    let mut whole = true;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        // A link or a picture: what it is called.
        let link = rest.strip_prefix('!').unwrap_or(rest);
        if let Some(inside) = link.strip_prefix('[')
            && let Some((name, after)) = inside.split_once("](")
            && let Some((_, after)) = after.split_once(')')
            && !name.contains('[')
        {
            out.push_str(name);
            rest = after;
            continue;
        }
        if c == '`' {
            let ticks = rest.len() - rest.trim_start_matches('`').len();
            let (mark, inside) = rest.split_at(ticks);
            if let Some((code, after)) = inside.split_once(mark) {
                if is_name(code) {
                    out.push_str(code);
                } else {
                    out.push_str("a command");
                    whole = false;
                }
                rest = after;
                continue;
            }
        }
        rest = &rest[c.len_utf8()..];
        match c {
            '*' | '`' | '~' if !rest.starts_with('/') => {}
            // Within a name it belongs to it.
            '_' if !(out.ends_with(char::is_alphanumeric)
                && rest.starts_with(char::is_alphanumeric)) => {}
            '_' => out.push(' '),
            c if is_picture(c) => {}
            c => out.push(c),
        }
    }
    (out, whole)
}

/// Whether what is set as code is a name one can say: `Firefox`, `notes.txt`, `/etc/fstab`.
fn is_name(code: &str) -> bool {
    let odd = |c: char| !(c.is_alphanumeric() || " ._/~-+'".contains(c));
    !code.contains(odd) && !code.contains(" -") && code.split_whitespace().count() < 5
}

/// An emoji, or what belongs to one.
fn is_picture(c: char) -> bool {
    matches!(u32::from(c), 0x1F000..=0x1FAFF | 0x2190..=0x21FF | 0x2500..=0x27BF | 0x2B00..=0x2BFF
        | 0xFE0F | 0x200D | 0xE0000..=0xE007F)
}

/// The beginning of a sentence that is too long, up to a comma or a word.
fn cut(sentence: &str) -> String {
    let end = sentence.char_indices().nth(LONGEST).map(|(at, _)| at);
    let begins = &sentence[..end.unwrap_or(sentence.len())];
    let half = begins.len() / 2;
    let at = begins.rfind([',', ';']).filter(|at| *at > half);
    let at = at.or_else(|| begins.rfind(' ')).unwrap_or(begins.len());
    format!("{}.", begins[..at].trim_end_matches([',', ';', ' ']))
}

/// Whether `text` is in English, or too short to tell: by its letters, and by the small words of it
/// and of the languages it might be instead.
pub fn is_english(text: &str) -> bool {
    const ENGLISH: &str = " the a an is are was were be been to of and in on it its i you your that this \
        there for with not no have has had from at by or as if can could would will what which who how \
        they them he she we my me do did does done all some any more one two now up out about ";
    // Those that English has, too, count for it.
    const OTHERS: &str = " der die das und ist nicht ich du sie wir ein eine einen den dem mit auf für von \
        zu im am es sind war wurde wird haben habe hat auch noch kein keine wie was wenn oder aber \
        le la les un une des du et est pas je tu il elle nous vous dans pour sur avec que qui ce cette \
        ne sont au aux plus \
        el los las una y es no por para con del se lo al está son como pero más \
        il gli di che non per sono è nel della sul con ho hai \
        o os as um uma e não em do da dos das com seu sua está \
        de het een en van niet dat met zijn voor ik je op te aan maar ook \
        och är att det som på av inte jag har med till den ett \
        og er ikke det som til på jeg \
        ja on ei se että oli ovat mutta tai myös hän minä \
        nie jest się na z że do i w to jak ale ";
    let letters = text.chars().filter(|c| c.is_alphabetic());
    let (mut latin, mut other) = (0, 0);
    for c in letters {
        if u32::from(c) < 0x250 {
            latin += 1;
        } else {
            other += 1;
        }
    }
    if other * 5 > latin {
        return false;
    }
    let (mut here, mut there) = (0, 0);
    for word in text.to_lowercase().split(|c: char| !c.is_alphabetic()) {
        let word = format!(" {word} ");
        if word.len() < 3 {
            continue;
        }
        if ENGLISH.contains(&word) {
            here += 1;
        } else if OTHERS.contains(&word) {
            there += 1;
        }
    }
    there <= here
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(answer: &str) -> String {
        spoken(answer)
    }

    #[test]
    fn plain_words_are_said_as_they_are() {
        for text in [
            "Firefox is open.",
            "It costs 3.50 € at Dr. Smith's, e.g. on Monday. Shall I go on?",
            "It's 24/7, and/or never.",
        ] {
            assert_eq!(said(text), text);
        }
        assert_eq!(said("Done"), "Done.");
        assert_eq!(said("One line\nand the next."), "One line and the next.");
    }

    #[test]
    fn marks_are_not_read() {
        let answer = "## Your **letters**\n\n- *One* from the bank\n- One from __Anna__ 🎉\n1. `notes.txt` \
            is new:\n\n---\n> See [the page](https://example.org/a?b=c), or snake_case.";
        assert_eq!(
            said(answer),
            "Your letters. One from the bank. One from Anna. notes.txt is new. See the page, or snake \
             case."
        );
    }

    #[test]
    fn code_tables_and_addresses_are_left_to_the_eyes() {
        let answer = "Run this:\n```sh\nrm -rf target\n```\nThen look.";
        assert_eq!(
            said(answer),
            "Run this. Then look. The rest is on the screen."
        );
        let table = "Two files.\n\n| Name | Size |\n|---|---|\n| a | 1 |\n";
        assert_eq!(said(table), "Two files. The rest is on the screen.");
        assert_eq!(
            said("It is at https://example.org/a/b?c=d, and `ls -la | wc` counts."),
            "It is at a link, and a command counts. The rest is on the screen."
        );
        assert_eq!(
            said("I saved it as /home/ada/Documents/2026/report.pdf, and in ~/Music/."),
            "I saved it as report.pdf, and in Music."
        );
        assert_eq!(
            said("The commit is 0a1604157a6c659480e779361a61f809451d0d49."),
            "The commit is a code. The rest is on the screen."
        );
        assert_eq!(said("```\nls\n```"), "The answer is on the screen.");
        assert_eq!(said(""), "The answer is on the screen.");
        // Never closed.
        assert_eq!(
            said("Look.\n```\nsecret stuff"),
            "Look. The rest is on the screen."
        );
    }

    #[test]
    fn a_long_answer_ends_at_a_sentence() {
        let sentence = "This is one of many sentences that say about the same as the others do.";
        let answer = [sentence; 12].join(" ");
        let said_of_it = said(&answer);
        assert!(said_of_it.ends_with("others do. The rest is on the screen."));
        let length = said_of_it.chars().count();
        assert!(
            (300..=LONGEST + REST.len() + 1).contains(&length),
            "{length}"
        );
        // One without an end.
        let endless = "and then it goes on, ".repeat(60);
        let said_of_it = said(&endless);
        assert!(
            said_of_it.ends_with("goes on. The rest is on the screen."),
            "{said_of_it}"
        );
        assert!(said_of_it.chars().count() < LONGEST + 40);
    }

    #[test]
    fn an_answer_is_said_whatever_it_is_about() {
        for text in [
            "I ask before I pay or delete something, and you type your passwords yourself.",
            "The code for the gate is 4711.",
            "Anna writes that she is late.",
        ] {
            assert_eq!(said(text), text);
        }
    }

    #[test]
    fn a_request_is_named_in_a_few_words() {
        assert_eq!(title("open firefox."), "open firefox");
        assert_eq!(
            title("look for the cheapest flight to Lisbon in March and book it"),
            "look for the cheapest flight to, and so on"
        );
        assert_eq!(title("```"), "another request");
    }

    #[test]
    fn english_is_told_from_other_languages() {
        for text in [
            "Firefox is open.",
            "I found three letters from the bank.",
            "Done.",
            "Café Müller is on the left.",
            "It is 5 o'clock.",
        ] {
            assert!(is_english(text), "{text}");
        }
        for text in [
            "Firefox ist jetzt offen.",
            "Ich habe drei Briefe von der Bank gefunden.",
            "J'ai trouvé trois lettres de la banque.",
            "He encontrado tres cartas del banco en la carpeta.",
            "Ho trovato tre lettere della banca.",
            "Löysin kolme kirjettä pankilta, ja ne ovat kansiossa.",
            "Я нашёл три письма.",
            "我找到了三封信。",
        ] {
            assert!(!is_english(text), "{text}");
        }
    }
}
