//! The text an approval's card shows of what an action goes into: a terminal's command line, a
//! text field. The agent's own keys take a moment to show there, and a person who saw the
//! beginning of a command would approve one they can't see. So it is read until it holds what was
//! typed and stays the same ([`settled`]), for a short while; when that doesn't come, the card
//! says that it couldn't be read in full ([`told`]) rather than show a part as if it were all.

use std::thread;
use std::time::{Duration, Instant};

use unicode_segmentation::UnicodeSegmentation;

/// How the text is read until it has settled.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// How long between two reads.
    pub every: Duration,
    /// How many reads in a row must give the same.
    pub reads: usize,
    /// How long it may take.
    pub limit: Duration,
}

/// For a card.
pub const PACE: Pace = Pace {
    every: Duration::from_millis(50),
    reads: 4,
    limit: Duration::from_secs(2),
};

/// The longest text a card shows, in characters, and how much of its end is shown when it is
/// longer: a command does its worst at either end.
const SHOWN: usize = 4000;
const SHOWN_END: usize = 1000;

/// Why a text can't be shown as all there is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doubt {
    /// It doesn't hold all that was typed.
    Typed,
    /// It went on changing.
    Changing,
    /// It begins above the top of the terminal.
    Above,
    /// Its beginning may not be drawn, or its end, or both.
    CutBefore,
    CutAfter,
    CutAround,
    /// It can't be read.
    Unread,
}

/// Reads until [`Pace::reads`] in a row give the `same` and `holds` says that what was typed is
/// there: what was read last, with the doubt left when that didn't come in time.
pub fn settled<T>(
    pace: Pace,
    mut read: impl FnMut() -> Option<T>,
    same: impl Fn(&T, &T) -> bool,
    holds: impl Fn(&T) -> bool,
) -> (Option<T>, Option<Doubt>) {
    let started = Instant::now();
    let mut last: Option<T> = None;
    let mut count = 0;
    loop {
        let now = read();
        let again = match (&last, &now) {
            (Some(last), Some(now)) => same(last, now),
            (None, None) => true,
            _ => false,
        };
        count = if again { count + 1 } else { 1 };
        let still = count >= pace.reads;
        match &now {
            // What gives no text gives none a moment later either.
            None if still => return (None, Some(Doubt::Unread)),
            Some(text) if still && holds(text) => return (now, None),
            _ => {}
        }
        if started.elapsed() >= pace.limit {
            let doubt = match now {
                None => Doubt::Unread,
                Some(_) if still => Doubt::Typed,
                Some(_) => Doubt::Changing,
            };
            return (now, Some(doubt));
        }
        last = now;
        thread::sleep(pace.every);
    }
}

/// Whether what is before the cursor, `before`, ends with the text `typed` there; without it,
/// whether the `line` holds it. Spaces and line ends don't count: a shell that wraps a line
/// itself puts its own there.
pub fn holds_typed(line: &str, before: Option<&str>, typed: &str) -> bool {
    let typed = bare(typed);
    match before {
        Some(before) => bare(before).ends_with(&typed),
        None => {
            let line = bare(line);
            let rest = line.rfind(&typed).map(|at| &line[at + typed.len()..]);
            typed.is_empty() || rest.is_some_and(|rest| !ends_as_prompt(rest))
        }
    }
}

/// The same of text on both sides of the cursor.
pub fn holds_around(line: &str, before: Option<&str>, typed: &str, after: &str) -> bool {
    match before {
        Some(there) => {
            holds_typed(line, before, typed)
                && (after.is_empty() || bare(line).contains(&bare(&format!("{there}{after}"))))
        }
        None => holds_typed(line, None, &format!("{typed}{after}")),
    }
}

/// The same of a text in which each tab may have completed something, or done nothing. Without any other
/// character in it, whether more than a prompt is there.
pub fn holds_completed(line: &str, before: Option<&str>, typed: &str) -> bool {
    let there = bare(before.unwrap_or(line));
    let mut rest = there.as_str();
    for part in typed.split('\t').map(bare) {
        match rest.find(&part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    let last = bare(typed.rsplit('\t').next().unwrap_or_default());
    let shown = match before {
        Some(_) if !last.is_empty() => there.ends_with(&last),
        _ => !ends_as_prompt(rest),
    };
    shown && !there.is_empty()
}

/// Whether they are the same but for those.
pub fn same(a: &str, b: &str) -> bool {
    bare(a) == bare(b)
}

/// `text` without its spaces and line ends.
fn bare(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Whether `text` ends as a shell's prompt does. So what was found before that is a part of the prompt,
/// as the name of the directory, and not what was typed after it.
fn ends_as_prompt(text: &str) -> bool {
    text.ends_with(['$', '#', '%', '>', '❯', '➜', '»', '›', 'λ'])
}

/// `what` ("The command line") as the card shows it: its `text` alone when that is all of it, and
/// otherwise with why it isn't said first.
pub fn told(what: &str, text: &str, doubt: Option<Doubt>) -> String {
    let why = match doubt {
        None => return shown(text),
        Some(Doubt::Unread) => return format!("{what} couldn't be read."),
        Some(Doubt::Typed) => "not all that was typed shows there",
        Some(Doubt::Changing) => "it keeps changing",
        Some(Doubt::Above) => "it begins above the top of the terminal",
        Some(Doubt::CutBefore) => "the terminal may leave out its beginning",
        Some(Doubt::CutAfter) => "the terminal may leave out its end",
        Some(Doubt::CutAround) => "the terminal may leave out its beginning and its end",
    };
    format!(
        "{what} couldn't be read in full: {why}. This is what shows:\n{}",
        shown(text)
    )
}

/// `text`, or its beginning and end when it is too long for a card, which then says so first.
pub fn shown(text: &str) -> String {
    let all: Vec<char> = text.chars().collect();
    if all.len() <= SHOWN {
        return text.to_owned();
    }
    let left_out = all.len() - SHOWN;
    let begin: String = all[..SHOWN - SHOWN_END].iter().collect();
    let end: String = all[all.len() - SHOWN_END..].iter().collect();
    format!(
        "Too long to show in full: {left_out} of its {} characters are left out in the middle.\n\
         {begin}\n[… {left_out} characters not shown …]\n{end}",
        all.len()
    )
}

/// The most characters shown as one. The longest in real words have about ten: कार्त्स्न्य ("whole")
/// ends in one of nine.
const AS_ONE: usize = 12;

/// `text` with what can't be seen in it written out (`⟨U+202E⟩`): control characters, and those that
/// turn the text round or have no width, which make it read as something it isn't. So is what comes
/// after the first [`AS_ONE`] of characters that some scripts join to one without an end: no line
/// breaks in there, so a card would get wider than the screen, with its beginning and end outside.
/// Nor does one in a row of tabs, so a tab is an arrow and three spaces.
pub fn visible(text: &str) -> String {
    written_out(text, |before, c| {
        (c.is_control() && c != '\n') || invisible(before, c)
    })
}

/// `text` with only that written out of [`visible`] which no line breaks in: for the steps of a
/// request, which are told and not approved.
pub fn breakable(text: &str) -> String {
    written_out(text, |_, _| false)
}

/// `text` with the characters written out that are `hidden` after the one before them, and what
/// joins them without an end, and tabs as [`visible`] has them.
fn written_out(text: &str, hidden: impl Fn(Option<char>, char) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut before = None;
    let mut starts = text.grapheme_indices(true).map(|(at, _)| at).peekable();
    // Of the characters shown as one, how many came before.
    let mut joined = 0;
    for (at, c) in text.char_indices() {
        let starts_one = starts.next_if_eq(&at).is_some();
        joined = if starts_one && !joins(c) {
            0
        } else {
            joined + 1
        };
        // Only signs drawn with what follows join a plain character, and it is the last then.
        let endless = joined >= AS_ONE && !c.is_ascii() && c != '⟨';
        if c == '\t' {
            out += "⇥   ";
        } else if endless || hidden(before, c) {
            out += &format!("⟨U+{:04X}⟩", u32::from(c));
        } else {
            out.push(c);
        }
        before = Some(c);
    }
    out
}

/// Whether `c` is drawn with what is before it although Unicode says that it begins a character of
/// its own: the vowels of some scripts of South-East Asia, and a letter of Zanabazar Square. Pango
/// breaks no line before them.
fn joins(c: char) -> bool {
    matches!(
        c,
        '\u{102b}' | '\u{102c}' | '\u{1038}' | '\u{1062}'..='\u{1064}' | '\u{1067}'..='\u{106d}'
            | '\u{1083}' | '\u{1087}'..='\u{108c}' | '\u{108f}' | '\u{109a}'..='\u{109c}'
            | '\u{1a61}' | '\u{1a63}' | '\u{1a64}' | '\u{aa7b}' | '\u{aa7d}' | '\u{11720}' | '\u{11a3a}'
            | '\u{11721}'
    )
}

/// Whether `text` holds what can't be seen in it, but for control characters: a command with it
/// isn't the one it looks like.
pub fn has_invisible(text: &str) -> bool {
    let before = std::iter::once(None).chain(text.chars().map(Some));
    before.zip(text.chars()).any(|(b, c)| invisible(b, c))
}

/// Whether `c` turns the text round, or shows nothing at all where it stands after `before`.
/// Emoji and some scripts join letters with a few of these, which is lost on a card and in a
/// terminal, but nowhere else.
fn invisible(before: Option<char>, c: char) -> bool {
    match c {
        // Soft hyphen, joiners, marks and overrides of direction, line separators, tags.
        '\u{ad}'
        | '\u{34f}'
        | '\u{61c}'
        | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{feff}'
        | '\u{fff9}'..='\u{fffb}'
        | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e0fff}' => true,
        // Letters without a shape.
        '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{2800}' | '\u{3164}'
        | '\u{ffa0}' => true,
        // Which of two shapes the sign before it has: an emoji's, but no letter's of a command.
        '\u{fe0e}' | '\u{fe0f}' => before.is_none_or(|b| b.is_ascii()),
        '\u{fe00}'..='\u{fe0d}' => true,
        _ => false,
    }
}

/// `text` as a line of the card, and all of it for below when the line can't hold it: a page may
/// name a button with a novel, which would push the reason and the answers off the screen.
pub fn headed(text: &str) -> (String, Option<String>) {
    const LINE: usize = 300;
    let text = visible(text);
    let line = text.replace('\n', " ⏎ ");
    if line.chars().count() <= LINE {
        return (line, None);
    }
    let short: String = line.chars().take(LINE).collect();
    (short + "…", Some(format!("In full:\n{text}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUICK: Pace = Pace {
        every: Duration::from_millis(1),
        reads: 3,
        limit: Duration::from_millis(200),
    };

    /// Reads `screens` one after another, the last again and again, until `typed` shows.
    fn read(screens: &[&str], typed: &str) -> (Option<String>, Option<Doubt>) {
        let mut next = 0;
        settled(
            QUICK,
            || {
                let now = screens[next.min(screens.len() - 1)];
                next += 1;
                Some(now.to_owned())
            },
            |a, b| a == b,
            |line| holds_typed(line, Some(line), typed),
        )
    }

    #[test]
    fn a_line_that_arrives_in_pieces_is_waited_for() {
        // As seen in a test: it stands still at its first letter for a while.
        let screens = [
            "$",
            "$ e",
            "$ e",
            "$ e",
            "$ e",
            "$ e",
            "$ echo te",
            "$ echo tester-ok",
        ];
        let (line, doubt) = read(&screens, "echo tester-ok");
        assert_eq!((line.as_deref(), doubt), (Some("$ echo tester-ok"), None));
        assert_eq!(
            told("The command line", &line.unwrap(), doubt),
            "$ echo tester-ok"
        );
    }

    #[test]
    fn a_line_that_wraps_holds_what_was_typed() {
        let typed = "echo aaaaaaaaaa bbbbbbbbbb cccc";
        // Wrapped by the terminal, which kitty joins again, and by the shell itself.
        assert!(holds_typed(
            "",
            Some("$ echo aaaaaaaaaa bbbbbbbbbb cccc"),
            typed
        ));
        assert!(holds_typed(
            "",
            Some("$ echo aaaaaaaaaa bb\n  bbbbbbbb cccc"),
            typed
        ));
        // The last row isn't there yet.
        assert!(!holds_typed("", Some("$ echo aaaaaaaaaa bb"), typed));
        // The same command run before, further up, is no sign of this one.
        assert!(!holds_typed("$ e", Some("$ e"), "echo tester-ok"));
        // Text after the cursor (a suggestion) isn't what was typed.
        assert!(!holds_typed(
            "$ echo tester-ok",
            Some("$ echo"),
            "echo tester-ok"
        ));
        assert!(holds_typed("$ echo 日本", None, "echo 日本"));
    }

    #[test]
    fn a_line_that_never_settles_is_said_to_be_partial() {
        let mut n = 0;
        let (line, doubt) = settled(
            QUICK,
            || {
                n += 1;
                Some(format!("$ {n}"))
            },
            |a, b| a == b,
            |_| true,
        );
        assert_eq!(doubt, Some(Doubt::Changing));
        let said = told("The command line", &line.unwrap(), doubt);
        assert!(
            said.starts_with("The command line couldn't be read in full: it keeps changing."),
            "{said}"
        );
        // One that stands still without what was typed, and one that can't be read.
        let (line, doubt) = read(&["$ e"], "echo tester-ok");
        assert_eq!(doubt, Some(Doubt::Typed));
        let said = told("The command line", &line.unwrap(), doubt);
        assert!(said.contains("couldn't be read in full") && said.ends_with("\n$ e"));
        let (line, doubt) = settled(QUICK, || None::<String>, |a, b| a == b, |_| true);
        assert_eq!((line, doubt), (None, Some(Doubt::Unread)));
        assert_eq!(
            told("The command line", "", doubt),
            "The command line couldn't be read."
        );
    }

    #[test]
    fn a_text_too_long_for_a_card_says_that_it_goes_on() {
        assert_eq!(shown(&"a".repeat(SHOWN)), "a".repeat(SHOWN));
        let long = format!("{}; rm -rf ~", "é".repeat(SHOWN));
        let said = shown(&long);
        assert!(said.starts_with("Too long to show in full: 10 of its 4010 characters"));
        assert!(said.ends_with("; rm -rf ~"), "its end shows too");
    }

    #[test]
    fn what_cant_be_seen_is_written_out() {
        assert_eq!(visible("echo 日本 é 🙂\n x"), "echo 日本 é 🙂\n x");
        assert_eq!(
            visible("a\u{202e}b\u{200b}c\u{7}"),
            "a⟨U+202E⟩b⟨U+200B⟩c⟨U+0007⟩"
        );
        for c in [
            '\u{202a}', '\u{2066}', '\u{2069}', '\u{200d}', '\u{feff}', '\u{3164}',
        ] {
            assert!(has_invisible(&format!("ls{c}")), "{c:?}");
        }
        assert!(has_invisible("ls\u{fe0f}"));
        assert!(!has_invisible("echo 日本 é 🙂 ❤\u{fe0f}\n\tx"));
        // Those have a rule of their own.
        assert!(!has_invisible("\u{7}"));
    }

    /// The most characters of `text` between which no line breaks.
    fn longest(text: &str) -> usize {
        let mut longest = 0;
        let mut now = 0;
        for one in text.graphemes(true) {
            let first = one.chars().next().unwrap();
            now = if joins(first) { now } else { 0 } + one.chars().count();
            longest = longest.max(now);
        }
        longest
    }

    #[test]
    fn characters_joined_without_an_end_are_written_out() {
        let hangul = visible(&"\u{1100}".repeat(300));
        assert!(hangul.starts_with(&("\u{1100}".repeat(12) + "⟨U+1100⟩⟨U+1100⟩")));
        assert_eq!(hangul.matches("⟨U+1100⟩").count(), 288);
        for endless in [
            "\u{1100}".repeat(300),
            // Consonants of Devanagari, each joined to the next; vowel signs and accents.
            "क\u{94d}".repeat(300),
            format!("क{}", "\u{93f}".repeat(300)),
            format!("က{}", "\u{102c}".repeat(300)),
            format!("e{}", "\u{301}".repeat(300)),
            "\u{11a3a}".repeat(300),
            // Signs that are drawn with what comes after them.
            "\u{600}".repeat(300),
            format!("👍{}", "\u{1f3fd}".repeat(300)),
            format!("rm {}가 ~", "\u{1100}".repeat(300)),
        ] {
            let shown = visible(&endless);
            // One more where the last joins what is written out after it.
            assert!(longest(&shown) <= AS_ONE + 1, "{shown}");
            // Shown again it is the same, and what is after it shows.
            assert_eq!(visible(&shown), shown);
            assert_eq!(visible(&format!("{endless} ok")), format!("{shown} ok"));
            assert_eq!(breakable(&endless), shown);
        }
    }

    #[test]
    fn a_line_breaks_between_tabs() {
        let script = "if a; then\n\t\tb\nfi";
        assert_eq!(visible(script), "if a; then\n⇥   ⇥   b\nfi");
        assert_eq!(breakable(script), visible(script));
    }

    #[test]
    fn real_sentences_stay_as_they_are() {
        for text in [
            "모든 인간은 태어날 때부터 자유로우며 그 존엄과 권리에 있어 동등하다.",
            // The same in single letters, as a Mac names files.
            "\u{1106}\u{1169}\u{1103}\u{1173}\u{11ab} \u{110b}\u{1175}\u{11ab}\u{1100}\u{1161}\u{11ab}",
            "सभी मनुष्यों को गौरव और अधिकारों के मामले में जन्मजात स्वतन्त्रता और समानता प्राप्त है।",
            "कार्त्स्न्यं च राष्ट्र्यं संस्कृतम्",
            "มนุษย์ทั้งหลายเกิดมามีอิสระและเสมอภาคกันในเกียรติศักดิ์และสิทธิ น้ำ",
            "يولد جميع الناس أحرارًا متساوين في الكرامة والحقوق. وَلَدٌ مُحَمَّدٌ",
            "সমস্ত মানুষ স্বাধীনভাবে সমান মর্যাদা এবং অধিকার নিয়ে জন্মগ্রহণ করে।",
            "பிரதியொரு சுதந்திரமாகவே பிறக்கின்றனர்",
            "လူတိုင်းသည် တူညီလွတ်လပ်သော ဂုဏ်သိက္ခာဖြင့် မွေးဖွားလာသူများဖြစ်သည်။",
            "មនុស្សទាំងអស់ កើតមកមានសេរីភាព និងសមភាព ស្ត្រី",
            "Tất cả mọi người sinh ra đều được tự do, Zu\u{308}rich",
            "👍🏽 🇫🇮🇦🇹🇩🇪 ❤\u{fe0f} 1\u{fe0f}\u{20e3}",
        ] {
            assert_eq!(visible(text).replace("⟨U+FE0F⟩", "\u{fe0f}"), text);
            assert_eq!(breakable(text), text);
        }
        // Emoji joined to one come apart, as before, and each is still seen.
        assert_eq!(visible("👩\u{200d}👧"), "👩⟨U+200D⟩👧");
        assert_eq!(breakable("👩\u{200d}👧"), "👩\u{200d}👧");
    }

    #[test]
    fn a_name_too_long_for_a_line_is_below_in_full() {
        assert_eq!(headed("button \"Send\""), ("button \"Send\"".into(), None));
        assert_eq!(headed("a\nb").0, "a ⏎ b");
        let long = "x".repeat(5000);
        let (line, all) = headed(&long);
        assert_eq!(line.chars().count(), 301);
        assert_eq!(all.unwrap(), format!("In full:\n{long}"));
    }
}
