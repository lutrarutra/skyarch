//! What of a window's words tells whether an approval still fits it: titles without what changes
//! on its own, texts without the time that passes, and the amounts of money among them.
//!
//! What is left out here is never seen to change, so it is little, and less where the approval
//! needs a key press (`strict`): there a needless second card is the smaller harm. Relative times
//! are known in English only; in another language they count as a change.

/// Marks a program puts before its title while it works: braille spinners and those of Claude
/// Code, quarter circles, hourglasses. Any other sign may mean something (`-5`, `#general`).
fn spins(c: char) -> bool {
    matches!(c, '\u{2800}'..='\u{28ff}') || "✳✶✻✽✢·◐◓◑◒⏳⌛".contains(c)
}

/// A title without a spinner or a count of new messages at its very start (`(3) Inbox`). A count
/// before the application's name (`Inbox (3) - Mail`) is left out unless `strict`: `invoice (1) -
/// Viewer` is written the same way.
pub fn title(title: &str, strict: bool) -> String {
    let start = title.trim_start_matches(|c: char| spins(c) || c.is_whitespace());
    let mut rest = after_count(start)
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .unwrap_or(start)
        .trim()
        .to_owned();
    if strict {
        return rest;
    }
    let app = [" - ", " — ", " – "]
        .iter()
        .filter_map(|dash| rest.rfind(dash))
        .max();
    if let Some(app) = app
        && let Some(open) = rest[..app].rfind('(')
        && after_count(&rest[open..app]) == Some("")
    {
        rest = format!("{}{}", rest[..open].trim_end(), &rest[app..]);
    }
    without_times(&rest, true)
}

/// What follows a number in brackets that `text` begins with.
fn after_count(text: &str) -> Option<&str> {
    let inside = text.strip_prefix('(')?;
    let rest = inside.trim_start_matches(|c: char| c.is_ascii_digit());
    (rest.len() < inside.len())
        .then(|| rest.strip_prefix(')'))
        .flatten()
}

/// Units of the time that has passed.
const UNITS: [&str; 26] = [
    "s", "sec", "secs", "second", "seconds", "m", "min", "mins", "minute", "minutes", "h", "hr",
    "hrs", "hour", "hours", "d", "day", "days", "w", "week", "weeks", "mo", "month", "months",
    "year", "years",
];

/// `text` in single spaces, without the times that pass by themselves: `5 minutes ago`, `just
/// now`, and with `clocks` also `12:30` and an age on its own, `5m`.
pub fn without_times(text: &str, clocks: bool) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let bare: Vec<String> = words
        .iter()
        .map(|w| {
            w.trim_matches(|c: char| ",.;()[]•·|".contains(c))
                .to_lowercase()
        })
        .collect();
    let is = |i: usize, what: &str| bare.get(i).is_some_and(|w| w == what);
    let mut kept = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let age = age(&bare[i..]);
        let mut passed = 0;
        if age > 0 && is(i + age, "ago") {
            passed = age + 1;
        } else if is(i, "just") && is(i + 1, "now") {
            passed = 2;
        } else if clocks && age == words.len() {
            passed = age;
        } else if clocks && clock(&bare[i]) {
            passed = 1 + usize::from(is(i + 1, "am") || is(i + 1, "pm"));
        }
        if passed == 0 {
            kept.push(words[i]);
        }
        i += passed.max(1);
    }
    kept.join(" ")
}

/// How many of the `words` in front are an age: `5 minutes`, `5m`, `an hour`.
fn age(words: &[String]) -> usize {
    let Some(first) = words.first() else {
        return 0;
    };
    let unit = first.trim_start_matches(|c: char| c.is_ascii_digit());
    let counted = unit.len() < first.len();
    if counted && UNITS.contains(&unit) {
        return 1;
    }
    let number = (counted && unit.is_empty()) || ["a", "an", "one"].contains(&first.as_str());
    let then = words.get(1).is_some_and(|w| UNITS.contains(&w.as_str()));
    if number && then { 2 } else { 0 }
}

/// Whether a word is a time of day: `9:05`, `12:30:15`, `9:05pm`.
fn clock(word: &str) -> bool {
    let word = word.trim_end_matches("am").trim_end_matches("pm");
    let parts: Vec<&str> = word.split(':').collect();
    (2..=3).contains(&parts.len())
        && parts.iter().enumerate().all(|(i, p)| {
            p.chars().all(|c| c.is_ascii_digit()) && (p.len() == 2 || (i == 0 && p.len() == 1))
        })
}

/// Currencies written as letters; signs are known by their place in Unicode.
const CURRENCIES: [&str; 32] = [
    "USD", "EUR", "GBP", "CHF", "SEK", "NOK", "DKK", "ISK", "PLN", "CZK", "HUF", "RON", "BGN",
    "TRY", "UAH", "RUB", "JPY", "CNY", "HKD", "TWD", "KRW", "INR", "SGD", "AUD", "NZD", "CAD",
    "MXN", "BRL", "ZAR", "ILS", "kr", "zł",
];

/// Words before the number that counts most: a page may leave the currency to the reader. English,
/// and what they are in some other languages. None that a date follows (`due`).
const TOTALS: [&str; 30] = [
    "total",
    "subtotal",
    "sum",
    "amount",
    "price",
    "balance",
    "pay",
    "gesamt",
    "gesamtsumme",
    "gesamtbetrag",
    "summe",
    "zwischensumme",
    "betrag",
    "preis",
    "saldo",
    "zahlen",
    "montant",
    "prix",
    "solde",
    "totale",
    "importo",
    "prezzo",
    "importe",
    "precio",
    "suma",
    "yhteensä",
    "summa",
    "hinta",
    "belopp",
    "totalt",
];

/// Whether `text` ends with one of [`TOTALS`], or one and a word more (`Total price:`, `Sum incl.`).
fn ends_with_total(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .rev()
        .filter(|word| !word.is_empty())
        .take(2)
        .take_while(|word| !word.contains(|c: char| c.is_ascii_digit()))
        .any(|word| TOTALS.contains(&word.to_lowercase().as_str()))
}

/// Whether what follows a number leaves it one without a unit: `25`, `25.`, `25 (incl. VAT)`, and
/// not `25 MB`, `25 %`, `3/5` or `12:30`, which may count on by themselves.
fn unitless(after: &str) -> bool {
    let next = after.trim_start().chars().next();
    next.is_none_or(|c| !c.is_alphanumeric() && !"%‰/:°".contains(c))
}

/// How far from a number its currency is looked for, in characters.
const NEAR: usize = 8;

fn sign(c: char) -> bool {
    "$¢£¤¥".contains(c) || matches!(c, '\u{20a0}'..='\u{20cf}')
}

/// The amounts of money in `text`, as written: numbers by a currency, with two decimals
/// (`1,299.00`), or after a word such as "Total", which may end the `label` before it. No dates and
/// no times.
pub fn amounts(label: &str, text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let digit = |i: usize| chars.get(i).is_some_and(char::is_ascii_digit);
    let between = |i: usize| {
        // A space only before a group of three: `1 299,00`.
        let group = (1..=3).all(|n| digit(i + n)) && !digit(i + 4);
        match chars[i] {
            ' ' | '\u{a0}' | '\u{202f}' => group,
            c => ".,'’".contains(c) && digit(i + 1),
        }
    };
    let mut found = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !digit(i) {
            i += 1;
            continue;
        }
        let from = i;
        while i < chars.len() && (digit(i) || (i > from && between(i))) {
            i += 1;
        }
        let number: String = chars[from..i].iter().collect();
        let before: String = chars[from.saturating_sub(NEAR)..from].iter().collect();
        let after: String = chars[i..].iter().take(NEAR).collect();
        // The word or sign right by the number, or one space away.
        let word = |text: &str| {
            text.split(|c: char| !c.is_alphanumeric())
                .next()
                .unwrap_or_default()
                .to_owned()
        };
        let minus = ['-', '−'];
        let left = before.trim_end().trim_end_matches(minus).trim_end();
        let code = left
            .rsplit(|c: char| !c.is_alphanumeric())
            .next()
            .unwrap_or_default();
        let right = after.trim_start();
        let code_after = word(right);
        let money = left.ends_with(sign)
            || right.starts_with(sign)
            || CURRENCIES.contains(&code)
            || CURRENCIES.contains(&code_after.as_str());
        let first = chars[..from].iter().all(|c| !c.is_alphanumeric());
        let total = unitless(&after)
            && !dated(&number)
            && (ends_with_total(&chars[..from].iter().collect::<String>())
                || (first && ends_with_total(label)));
        if money || total || two_decimals(&number) {
            let negative = before.trim_end().ends_with(minus)
                || before
                    .trim_end()
                    .trim_end_matches(sign)
                    .trim_end()
                    .ends_with(minus);
            let mut amount = String::new();
            if negative {
                amount.push('-');
            }
            amount += &number;
            if let Some(c) = right.chars().next().filter(|c| sign(*c)) {
                amount.push(c);
            } else if CURRENCIES.contains(&code_after.as_str()) {
                amount += &format!(" {code_after}");
            } else if let Some(c) = left.chars().last().filter(|c| sign(*c)) {
                amount.insert(usize::from(negative), c);
            } else if CURRENCIES.contains(&code) {
                amount += &format!(" {code}");
            }
            found.push(amount);
        }
    }
    found
}

/// Whether a number is written as a date or a version is, `12.10.2026`, and not in groups of three.
fn dated(number: &str) -> bool {
    let groups: Vec<&str> = number.split(|c: char| !c.is_ascii_digit()).collect();
    match groups.as_slice() {
        [_, middle @ .., last] => last.len() > 3 || middle.iter().any(|g| g.len() != 3),
        _ => false,
    }
}

/// Whether a number ends in two decimals: `9.99`, `1.299,00`, and not `01.02.26`.
fn two_decimals(number: &str) -> bool {
    let groups: Vec<&str> = number.split(|c: char| !c.is_ascii_digit()).collect();
    match groups.as_slice() {
        [_, last] => last.len() == 2,
        [first, middle @ .., last] => {
            first.len() <= 3 && last.len() == 2 && middle.iter().all(|g| g.len() == 3)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_keeps_what_tells_it_apart() {
        for strict in [false, true] {
            let title = |t| title(t, strict);
            assert_eq!(title("(3) Inbox"), title("(12) Inbox"));
            assert_eq!(title("⠋ cargo test"), "cargo test");
            assert_eq!(title("✳ (2) Fix the bar"), "Fix the bar");
            assert_eq!(title("~/dev (main"), "~/dev (main");
            for (a, b) in [
                ("Invoice 12", "Invoice 13"),
                ("invoice (1).pdf", "invoice (2).pdf"),
                ("invoice (1).pdf - Viewer", "invoice (2).pdf - Viewer"),
                ("Delete (3) files", "Delete (500) files"),
                ("-5 EUR", "5 EUR"),
                ("#general", "@general"),
                ("notes (draft)", "notes (final)"),
                ("(1).pdf", "(2).pdf"),
            ] {
                assert_ne!(title(a), title(b));
            }
        }
        let mail = ["Inbox (3) - Mail", "Inbox (4) - Mail"];
        assert_eq!(title(mail[0], false), "Inbox - Mail");
        assert_eq!(title(mail[0], false), title(mail[1], false));
        // It may be a file's number: with a key press, better asked again.
        assert_ne!(title(mail[0], true), title(mail[1], true));
    }

    #[test]
    fn passing_time_is_no_change() {
        for (text, left) in [
            ("Anna, 5 minutes ago", "Anna,"),
            ("5m ago", ""),
            ("Just now", ""),
            ("sent an hour ago by Bo", "sent by Bo"),
            ("Pay now", "Pay now"),
            ("5 days left", "5 days left"),
            ("a minute", "a minute"),
            ("12:30", "12:30"),
            ("5m", "5m"),
        ] {
            assert_eq!(without_times(text, false), left, "{text}");
        }
        for (text, left) in [
            ("host 12:30 21-Dec", "host 21-Dec"),
            ("at 9:05 pm today", "at today"),
            ("9:05:33", ""),
            ("5m", ""),
            ("5 min", ""),
            ("run 5m", "run 5m"),
            ("ratio 1:2", "ratio 1:2"),
            ("::1", "::1"),
        ] {
            assert_eq!(without_times(text, true), left, "{text}");
        }
    }

    #[test]
    fn amounts_are_found_and_dates_are_not() {
        for (text, found) in [
            ("Total 9.99", vec!["9.99"]),
            ("Total: €1.299,00 incl. VAT", vec!["€1.299,00"]),
            ("$5 or 20 EUR", vec!["$5", "20 EUR"]),
            ("-5 EUR", vec!["-5 EUR"]),
            ("−$5.00", vec!["-$5.00"]),
            ("1 299,00 kr", vec!["1 299,00 kr"]),
            ("CHF 40", vec!["40 CHF"]),
            ("3 items, 12 kB", vec![]),
            ("12.10.2026 and 01.02.26 at 12:30", vec![]),
            ("version 6.18.33", vec![]),
        ] {
            assert_eq!(amounts("", text), found, "{text}");
        }
    }

    #[test]
    fn a_total_is_an_amount_without_its_currency() {
        for (before, text, found) in [
            ("", "Total 9 990", vec!["9 990"]),
            ("", "Total: 25", vec!["25"]),
            ("", "Gesamtsumme inkl. 1.299", vec!["1.299"]),
            ("", "Total price: -40 (incl. VAT)", vec!["-40"]),
            ("Total:", "25", vec!["25"]),
            ("Order total", "− 25", vec!["-25"]),
            // Counts, sizes and times go on by themselves.
            ("", "Total 25 files", vec![]),
            ("", "Total: 35 %", vec![]),
            ("", "Total 12:30", vec![]),
            ("", "Sum of 12.10.2026", vec![]),
            ("Total:", "25 MB of 40 MB", vec![]),
            ("Files", "25", vec![]),
            ("Total:", "Room 25", vec![]),
        ] {
            assert_eq!(amounts(before, text), found, "{before} {text}");
        }
    }
}
