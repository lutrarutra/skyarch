//! Words from other programs, made harmless to show: one line of a known length, without markup, control
//! characters or what turns text round.

/// `text` on one line, of at most `most` characters.
pub fn plain(text: &str, most: usize) -> String {
    let mut line = String::new();
    let (mut count, mut marks, mut gap) = (0, 0, false);
    for letter in text.chars() {
        if letter.is_whitespace() || letter.is_control() {
            gap = !line.is_empty();
            continue;
        }
        if is_unseen(letter) {
            continue;
        }
        // Marks piled on a letter would reach over the lines around it.
        marks = if is_mark(letter) { marks + 1 } else { 0 };
        if marks > 2 {
            continue;
        }
        let wanted = count + 1 + usize::from(gap);
        if wanted > most {
            // The last one makes room for the sign that there was more.
            line.pop();
            line.push('…');
            return line;
        }
        if gap {
            line.push(' ');
            gap = false;
        }
        line.push(letter);
        count = wanted;
    }
    line
}

/// The same for a text that may have markup, as a tooltip's: its tags are left out, and what they hold
/// stays.
pub fn unmarked(text: &str, most: usize) -> String {
    // Far more than is shown, whatever its tags are.
    let text: String = text.chars().take(most.saturating_mul(16)).collect();
    let mut bare = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(start) = rest.find('<') {
        bare.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let is_tag = after.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!');
        match after.find('>').filter(|_| is_tag) {
            Some(end) => {
                // Of a line that ends, or a paragraph, a space stays.
                bare.push(' ');
                rest = &after[end + 1..];
            }
            None => {
                bare.push('<');
                rest = after;
            }
        }
    }
    bare.push_str(rest);
    let bare = [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&apos;", "'"),
        ("&#39;", "'"),
        ("&nbsp;", " "),
        // The last: "&amp;lt;" is no "<".
        ("&amp;", "&"),
    ]
    .into_iter()
    .fold(bare, |text, (code, letter)| text.replace(code, letter));
    plain(&bare, most)
}

/// Draws nothing, or turns the text around it.
pub fn is_unseen(letter: char) -> bool {
    matches!(letter,
        '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
}

/// Is drawn on the letter before it.
pub fn is_mark(letter: char) -> bool {
    matches!(letter,
        '\u{300}'..='\u{36f}' | '\u{483}'..='\u{489}' | '\u{1ab0}'..='\u{1aff}'
        | '\u{1dc0}'..='\u{1dff}' | '\u{20d0}'..='\u{20ff}' | '\u{fe20}'..='\u{fe2f}')
}

/// What only skyarch's own parts of the bar are called. A program that says it is one of them goes by its
/// own name instead.
pub fn is_taken(name: &str) -> bool {
    const TAKEN: [&str; 21] = [
        "agent",
        "apps",
        "battery",
        "bluetooth",
        "clock",
        "ethernet",
        "internet",
        "microphone",
        "mute",
        "network",
        "networks",
        "power",
        "settings",
        "sound",
        "system",
        "volume",
        "wifi",
        "wireless",
        "workspaces",
        "audio",
        "stopagent",
    ];
    let bare: String = name
        .chars()
        .filter(|letter| letter.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    bare.contains("skyarch") || TAKEN.contains(&bare.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_line_of_a_known_length() {
        assert_eq!(plain("  Signal\n(3)\t ", 20), "Signal (3)");
        assert_eq!(plain("abcdef", 6), "abcdef");
        assert_eq!(plain("abcdefg", 6), "abcde…");
        assert_eq!(plain("ab cdefg", 3), "a…");
        assert_eq!(plain(&"x".repeat(1_000_000), 40).chars().count(), 40);
        assert_eq!(plain("", 5), "");
        // Turned round it would read as another name; "e" with a hundred accents would cover the bar.
        assert_eq!(plain("\u{202e}drocsiD\u{202c}", 20), "drocsiD");
        let piled = format!("e{}", "\u{301}".repeat(100));
        assert_eq!(plain(&piled, 20).chars().count(), 3);
    }

    #[test]
    fn a_tooltip_has_no_markup() {
        let said = "<b>Sync</b><br/>3 &lt; 4 files &amp;amp; <img src='http://x/'>done";
        assert_eq!(unmarked(said, 60), "Sync 3 < 4 files &amp; done");
        assert_eq!(unmarked("1 < 2 and 3 > 2", 60), "1 < 2 and 3 > 2");
        assert_eq!(unmarked("a <never closed", 60), "a <never closed");
        assert_eq!(unmarked(&"<i>".repeat(100_000), 60), "");
    }

    #[test]
    fn skyarchs_own_names_are_taken() {
        for name in [
            "skyarch",
            "Sky-Arch agent",
            "Wi-Fi",
            "Network",
            "BATTERY ",
            "Stop agent",
        ] {
            assert!(is_taken(name), "{name}");
        }
        for name in [
            "NetworkManager applet",
            "Discord",
            "Bluetooth headset helper",
            "",
        ] {
            assert!(!is_taken(name), "{name}");
        }
    }
}
