//! The text of a notification: the specification allows `<b>`, `<i>`, `<u>`, `<a href>` and `<img alt>` in it. All else
//! that looks like a tag is left out, and what comes of it is always sound markup for Pango.

use skyarch_tray::{is_mark, is_unseen};

/// The longest tag that is read as one, and the longest address, in bytes.
const TAG: usize = 2400;
const ADDRESS: usize = 2000;
/// How much of an address is shown before a click.
const SHOWN: usize = 160;

/// A text, ready to show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Body {
    /// For Pango: only `b`, `i`, `u` and `a`, each closed.
    pub markup: String,
    /// The same without them.
    pub plain: String,
}

impl Body {
    pub fn is_empty(&self) -> bool {
        self.plain.is_empty()
    }

    /// Of a text of skyarch's own, without markup.
    pub fn plain(text: &str) -> Body {
        let mut to = Writer {
            most: usize::MAX,
            lines: usize::MAX,
            ..Writer::default()
        };
        text.chars().for_each(|letter| to.letter(letter));
        to.end()
    }

    /// Of what a program sent: at most `most` characters on `lines` lines.
    pub fn read(text: &str, most: usize, lines: usize) -> Body {
        let mut to = Writer {
            most,
            lines,
            ..Writer::default()
        };
        let mut rest = text;
        while let Some(first) = rest.chars().next() {
            if to.full {
                break;
            }
            let taken = match first {
                '<' => tag(rest).map(|(tag, long)| {
                    to.tag(&tag);
                    long
                }),
                '&' => entity(rest).map(|(letter, long)| {
                    to.letter(letter);
                    long
                }),
                _ => None,
            };
            let taken = taken.unwrap_or_else(|| {
                to.letter(first);
                first.len_utf8()
            });
            rest = &rest[taken..];
        }
        to.end()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Tag {
    name: String,
    closes: bool,
    /// Its `href`, or its `alt`.
    says: String,
}

/// The tag at the start of `text`, and how long it is.
fn tag(text: &str) -> Option<(Tag, usize)> {
    let inside = text.strip_prefix('<')?;
    let closes = inside.starts_with('/');
    let named = &inside[usize::from(closes)..];
    if !named.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    // A ">" within quotes doesn't end it.
    let mut quote = None;
    let mut end = None;
    for (at, byte) in named.bytes().enumerate().take(TAG) {
        match (quote, byte) {
            (None, b'>') => {
                end = Some(at);
                break;
            }
            (None, b'"' | b'\'') => quote = Some(byte),
            (Some(open), _) if open == byte => quote = None,
            _ => (),
        }
    }
    let end = end?;
    let whole = &named[..end];
    let name = whole
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let wanted = match name.as_str() {
        "a" => "href",
        "img" => "alt",
        _ => "",
    };
    let says = attribute(&whole[name.len()..], wanted).unwrap_or_default();
    let long = 1 + usize::from(closes) + end + 1;
    Some((Tag { name, closes, says }, long))
}

/// What `wanted` is in the attributes of a tag, with its entities read.
fn attribute(mut text: &str, wanted: &str) -> Option<String> {
    loop {
        text = text.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        let (name, after) = text.split_once('=')?;
        let after = after.trim_start();
        let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, rest) = after[1..].split_once(quote)?;
        if name.trim().eq_ignore_ascii_case(wanted) {
            return Some(unescaped(value));
        }
        text = rest;
    }
}

fn unescaped(text: &str) -> String {
    let mut read = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let (letter, long) = entity(rest).unwrap_or((first, first.len_utf8()));
        read.push(letter);
        rest = &rest[long..];
    }
    read
}

/// The letter that the entity at the start of `text` stands for, and how long that is.
fn entity(text: &str) -> Option<(char, usize)> {
    let inside = text.strip_prefix('&')?;
    let end = inside.bytes().take(10).position(|byte| byte == b';')?;
    let name = &inside[..end];
    let letter = match name {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse(),
            };
            char::from_u32(code.ok()?)?
        }
    };
    Some((letter, end + 2))
}

/// The address of a link, if it leads to a web page or a mail address.
fn address(says: &str) -> Option<&str> {
    let says = says.trim();
    let scheme = says.split_once(':')?.0.to_ascii_lowercase();
    let known = ["http", "https", "mailto"].contains(&scheme.as_str());
    let odd = |c: char| c.is_whitespace() || c.is_control() || is_unseen(c);
    (known && says.len() <= ADDRESS && !says.contains(odd)).then_some(says)
}

fn escape(letter: char, to: &mut String) {
    match letter {
        '<' => to.push_str("&lt;"),
        '>' => to.push_str("&gt;"),
        '&' => to.push_str("&amp;"),
        '"' => to.push_str("&quot;"),
        letter => to.push(letter),
    }
}

#[derive(Default)]
struct Writer {
    body: Body,
    open: Vec<&'static str>,
    most: usize,
    lines: usize,
    /// Characters and line ends so far.
    count: usize,
    ends: usize,
    /// What is to come before the next letter.
    gap: bool,
    breaks: usize,
    marks: usize,
    full: bool,
}

impl Writer {
    fn letter(&mut self, letter: char) {
        if letter == '\n' {
            self.breaks += 1;
            return;
        }
        if letter.is_whitespace() {
            self.gap = true;
            return;
        }
        if letter.is_control() || is_unseen(letter) || self.full {
            return;
        }
        self.marks = if is_mark(letter) { self.marks + 1 } else { 0 };
        if self.marks > 2 {
            return;
        }
        self.space();
        if self.count >= self.most || self.ends >= self.lines {
            self.put('…');
            self.full = true;
            return;
        }
        self.put(letter);
    }

    /// The space, or the line ends, that came before what comes now.
    fn space(&mut self) {
        if !self.body.plain.is_empty() && self.breaks > 0 {
            // An empty line at most.
            for _ in 0..self.breaks.min(2) {
                self.ends += 1;
                self.put('\n');
            }
        } else if !self.body.plain.is_empty() && self.gap {
            self.put(' ');
        }
        (self.gap, self.breaks) = (false, 0);
    }

    fn put(&mut self, letter: char) {
        self.count += 1;
        self.body.plain.push(letter);
        escape(letter, &mut self.body.markup);
    }

    fn tag(&mut self, tag: &Tag) {
        let name = match tag.name.as_str() {
            "b" | "strong" => "b",
            "i" | "em" => "i",
            "u" => "u",
            "a" => "a",
            "img" => return tag.says.chars().for_each(|letter| self.letter(letter)),
            "br" | "p" | "div" | "li" => return self.breaks = self.breaks.max(1),
            _ => return,
        };
        let opened = self.open.iter().rposition(|open| *open == name);
        match (tag.closes, opened) {
            (true, Some(at)) => {
                // Those in it that weren't closed go with it.
                for open in self.open.drain(at..).rev() {
                    self.body.markup.push_str(&format!("</{open}>"));
                }
            }
            (true, None) | (false, Some(_)) => (),
            (false, None) => {
                // Outside of it: a link's line would go on under the space.
                self.space();
                if name == "a" {
                    let Some(address) = address(&tag.says) else {
                        return;
                    };
                    // Where it leads is told before the click: its words may say otherwise.
                    let mut quoted = String::new();
                    address.chars().for_each(|c| escape(c, &mut quoted));
                    let mut shown = String::new();
                    address
                        .chars()
                        .take(SHOWN)
                        .for_each(|c| escape(c, &mut shown));
                    let link = format!("<a href=\"{quoted}\" title=\"{shown}\">");
                    self.body.markup.push_str(&link);
                } else {
                    self.body.markup.push_str(&format!("<{name}>"));
                }
                self.open.push(name);
            }
        }
    }

    fn end(mut self) -> Body {
        for open in self.open.drain(..).rev() {
            self.body.markup.push_str(&format!("</{open}>"));
        }
        self.body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Body {
        Body::read(text, 200, 5)
    }

    #[test]
    fn the_tags_of_the_specification_stay_and_no_others() {
        let body = read("<b>Mira</b> &amp; <i>Jo</i> <blink>say</blink> <font size='99'>hi</font>");
        assert_eq!(body.markup, "<b>Mira</b> &amp; <i>Jo</i> say hi");
        assert_eq!(body.plain, "Mira & Jo say hi");
        assert_eq!(
            read("<img src='x' alt=\"a cat\"/> here").plain,
            "a cat here"
        );
        assert_eq!(read("one<br/>two").plain, "one\ntwo");
        // Not markup at all, as many programs send it.
        assert_eq!(read("1 < 2 & 3 > 2").markup, "1 &lt; 2 &amp; 3 &gt; 2");
        assert_eq!(read("a <3 b").plain, "a <3 b");
        assert_eq!(read("&bogus; &#65;&#x42;").plain, "&bogus; AB");
    }

    #[test]
    fn it_is_sound_whatever_comes() {
        assert_eq!(read("<b>bold <i>both").markup, "<b>bold <i>both</i></b>");
        assert_eq!(read("<b>a<i>b</b>c</i>").markup, "<b>a<i>b</i></b>c");
        assert_eq!(read("</b>a<b><b>b</b></b>").markup, "a<b>b</b>");
        assert_eq!(read("<b").markup, "&lt;b");
        assert_eq!(read("<a href=\"https://a.example/>\">x</a>").plain, "x");
        for text in ["<", "&", "<a", "<a href=", "&#;", "&#xffffffff;", "<é>"] {
            assert_eq!(read(text).plain, text);
        }
    }

    #[test]
    fn links_lead_to_pages_and_mail_only() {
        let link = read("<a href=\"https://a.example/?a=1&amp;b=2\">https://bank.example</a>");
        let to = "https://a.example/?a=1&amp;b=2";
        let says = format!("<a href=\"{to}\" title=\"{to}\">https://bank.example</a>");
        assert_eq!(link.markup, says);
        for to in [
            "file:///etc/passwd",
            "javascript:x()",
            "steam://run/1",
            "/bin/sh",
            "",
            "https://a\u{202e}b",
        ] {
            assert_eq!(read(&format!("<a href=\"{to}\">x</a>")).markup, "x", "{to}");
        }
        // Nothing gets out of the quotes.
        let odd = read("<a href='https://a.example/\"&gt;&lt;b&gt;'>x</a>");
        assert!(!odd.markup.contains("<b>"), "{}", odd.markup);
    }

    #[test]
    fn it_has_an_end() {
        let long = Body::read(&"<b>x</b> ".repeat(10_000), 50, 5);
        assert!(
            (50..=52).contains(&long.plain.chars().count()),
            "{}",
            long.plain
        );
        assert!(long.plain.ends_with('…'));
        assert_eq!(
            Body::read("a\n\n\n\n\nb\nc\nd\ne\nf\ng", 200, 5).plain,
            "a\n\nb\nc\nd\n…"
        );
        // Turned round, unseen, and piled up.
        assert_eq!(read("\u{202e}abc&#x202e;\u{200b}").plain, "abc");
        assert_eq!(
            read(&format!("e{}", "\u{301}".repeat(50)))
                .plain
                .chars()
                .count(),
            3
        );
    }
}
