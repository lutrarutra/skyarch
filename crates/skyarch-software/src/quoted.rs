//! Text from outside in a line of the card: a name, a publisher, a folder. In quotation marks it is
//! only that, whatever it says, as long as it can't end them itself or begin another line.

/// The longest text shown of one, in characters.
const LONGEST: usize = 120;

/// `text` in quotation marks, on one line, with none of its own.
pub fn quoted(text: &str) -> String {
    format!("“{}”", inner(text))
}

/// `text` as it stands when it is but a path or a name of a program, and else [`quoted`].
pub fn named(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "~/._-+*@:=".contains(c);
    if text.chars().all(plain) && text.len() <= LONGEST {
        text.to_owned()
    } else {
        quoted(text)
    }
}

/// `text` without quotation marks, and with what ends a line or can't be seen written out.
fn inner(text: &str) -> String {
    let mut out = String::new();
    for (at, c) in text.chars().enumerate() {
        if at == LONGEST {
            out.push('…');
            break;
        }
        match c {
            '"' | '“' | '”' | '„' | '‟' | '«' | '»' | '‹' | '›' | '″' | '‶' | '〝' | '〞'
            | '〟' | '❝' | '❞' | '＂' | '「' | '」' | '『' | '』' | '‘' | '’' | '‚' | '‛' => {
                out.push('\'')
            }
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                out += &format!("⟨U+{:04X}⟩", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_cant_end_its_quotation_or_its_line() {
        assert_eq!(quoted("GIMP"), "“GIMP”");
        assert_eq!(
            quoted("Me”, verified by Flathub. “x"),
            "“Me', verified by Flathub. 'x”"
        );
        assert_eq!(
            quoted("a\nVerified\u{2028}b"),
            "“a⟨U+000A⟩Verified⟨U+2028⟩b”"
        );
        assert_eq!(quoted("Conway's"), "“Conway's”");
        assert_eq!(quoted(&"x".repeat(500)).chars().count(), LONGEST + 3);
    }

    #[test]
    fn only_a_plain_name_stands_without_quotation_marks() {
        for plain in ["~/.config/app", "org.gtk.vfs.*", "vnd:0fd9+dev:0063"] {
            assert_eq!(named(plain), plain);
        }
        assert_eq!(named("~/My Games"), "“~/My Games”");
        assert_eq!(
            named("~/x; Publisher verified"),
            "“~/x; Publisher verified”"
        );
    }
}
