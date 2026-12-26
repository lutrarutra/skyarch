//! The text of a web page: what a reader of it would see, with its title and its links, out of the HTML.
//!
//! No browser, and no scripts: a page that is only made by its scripts has nearly no text here. What is
//! left out of what is there are scripts and styles, and what the page says isn't shown (`hidden`,
//! `display: none`), where text for agents and not for people would be.

use std::ops::Range;

/// The most links of a page kept.
const LINKS: usize = 1500;
/// Stands for a link in the text, until those shown are numbered: the first of the characters without a
/// meaning (the private use area), of which a page's own are left out.
const MARK: u32 = 0xe000;
/// How much text a page's own main part must have to be taken for the page.
const ENOUGH: usize = 400;

/// Elements with nothing to read in them, up to their end.
const LEFT_OUT: [&str; 13] = [
    "script", "style", "noscript", "template", "svg", "math", "iframe", "object", "canvas",
    "select", "button", "audio", "video",
];
/// Elements without an end.
const VOID: [&str; 13] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];
/// Elements that begin and end a line.
const BLOCKS: [&str; 34] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "caption",
    "dd",
    "details",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tr",
    "ul",
];

/// What was read of a page.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Read {
    pub title: String,
    /// Its text, a character from [`MARK`] on after each link.
    text: String,
    /// Where the links lead, as the page writes them.
    links: Vec<String>,
}

impl Read {
    /// A text that is no HTML.
    pub fn plain(text: &str) -> Read {
        Read {
            text: tidy(text),
            ..Read::default()
        }
    }

    /// The whole text, in parts of at most `most` bytes.
    pub fn parts(&self, most: usize) -> Vec<&str> {
        let mut parts = Vec::new();
        let mut rest = self.text.as_str();
        while rest.len() > most {
            let most = (0..=most).rev().find(|at| rest.is_char_boundary(*at));
            let head = &rest[..most.unwrap_or(0)];
            let at = [head.rfind('\n'), head.rfind(' ')]
                .into_iter()
                .flatten()
                .find(|at| *at > head.len() / 2)
                .unwrap_or(head.len());
            // One character that is longer than a part can't be.
            if at == 0 {
                break;
            }
            let (part, more) = rest.split_at(at);
            parts.push(part.trim());
            rest = more.trim_start();
        }
        if !rest.is_empty() || parts.is_empty() {
            parts.push(rest);
        }
        parts
    }

    /// `part` of the text with its links numbered (`the guide [1]`), and where each leads, as `to`
    /// has it, if it does: up to `most` of them.
    pub fn numbered(
        &self,
        part: &str,
        most: usize,
        to: impl Fn(&str) -> Option<String>,
    ) -> (String, Vec<String>) {
        let mut text = String::with_capacity(part.len());
        let mut links: Vec<String> = Vec::new();
        // Whether a number was the last: what follows it at once is another word.
        let mut numbered = false;
        for c in part.chars() {
            let Some(at) = marked(c) else {
                if std::mem::take(&mut numbered) && c.is_alphanumeric() {
                    text.push(' ');
                }
                text.push(c);
                continue;
            };
            let Some(link) = self.links.get(at).and_then(|link| to(link)) else {
                continue;
            };
            let known = links.iter().position(|l| *l == link);
            let number = match known {
                Some(at) => at + 1,
                None if links.len() < most => {
                    links.push(link);
                    links.len()
                }
                None => continue,
            };
            text += &format!(" [{number}]");
            numbered = true;
        }
        (text, links)
    }

    /// How many characters there are to read.
    pub fn chars(&self) -> usize {
        self.text.chars().filter(|c| marked(*c).is_none()).count()
    }
}

/// Which link `c` stands for.
fn marked(c: char) -> Option<usize> {
    let at = u32::from(c).checked_sub(MARK)? as usize;
    (at < LINKS).then_some(at)
}

/// Whether `c` is left out of a page's text: what can't be seen, which could be there for an agent
/// only, or make a text read as something else.
fn unseen(c: char) -> bool {
    (c.is_control() && !matches!(c, '\n' | '\t'))
        || matches!(
            u32::from(c),
            0xad | 0x34f
                | 0x61c
                | 0x115f
                | 0x1160
                | 0x17b4
                | 0x17b5
                | 0x180b..=0x180f
                | 0x200b..=0x200f
                | 0x2028..=0x202e
                | 0x2060..=0x206f
                | 0x3164
                | 0xe000..=0xf8ff
                | 0xfe00..=0xfe0f
                | 0xfeff
                | 0xffa0
                | 0xfff0..=0xfffb
                | 0xe0000..=0x10_ffff
        )
}

/// `text` without what can't be seen, and with no more than one empty line in a row.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut empty = 0;
    for line in text.lines() {
        let line: String = line.chars().filter(|c| !unseen(*c)).collect();
        let line = line.trim_end();
        empty = if line.is_empty() { empty + 1 } else { 0 };
        if empty < 2 {
            out += line;
            out.push('\n');
        }
    }
    out.trim().to_owned()
}

/// A line's worth of what the page has: its title.
pub fn line(text: &str, most: usize) -> String {
    let seen: String = text.chars().filter(|c| !unseen(*c)).collect();
    let words: Vec<&str> = seen.split_whitespace().collect();
    let line = words.join(" ");
    match line.chars().count() > most {
        true => line.chars().take(most).collect::<String>() + "…",
        false => line,
    }
}

/// A tag, from its `<` on.
struct Tag<'a> {
    name: String,
    closes: bool,
    attributes: &'a str,
    /// Where it ends in the page.
    end: usize,
}

/// The tag at `at`, where a `<` is; None when that is only a character.
fn tag(html: &str, at: usize) -> Option<Tag<'_>> {
    let bytes = html.as_bytes();
    let closes = bytes.get(at + 1) == Some(&b'/');
    let start = at + 1 + usize::from(closes);
    if !bytes.get(start)?.is_ascii_alphabetic() {
        return None;
    }
    let is_end = |b: &u8| b.is_ascii_whitespace() || matches!(b, b'/' | b'>');
    let length = bytes[start..].iter().position(is_end);
    let named = length.map_or(bytes.len(), |n| start + n);
    let mut quote = None;
    let mut value = false;
    let mut end = named;
    while let Some(&b) = bytes.get(end) {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            // A quote only counts where a value begins.
            None if value && matches!(b, b'"' | b'\'') => quote = Some(b),
            None if b == b'>' => break,
            None => {}
        }
        value = quote.is_none() && (b == b'=' || (value && b.is_ascii_whitespace()));
        end += 1;
    }
    Some(Tag {
        name: html[start..named].to_ascii_lowercase(),
        closes,
        attributes: &html[named..end],
        end: (end + 1).min(bytes.len()),
    })
}

/// The value of the attribute `name`; empty for one without a value.
fn attribute(attributes: &str, name: &str) -> Option<String> {
    let mut rest = attributes;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        if rest.is_empty() {
            return None;
        }
        let ends = |c: char| c.is_ascii_whitespace() || matches!(c, '=' | '/');
        let end = rest.char_indices().skip(1).find(|(_, c)| ends(*c));
        let (key, after) = rest.split_at(end.map_or(rest.len(), |(at, _)| at));
        let after = after.trim_start();
        let mut value = "";
        rest = after;
        if let Some(given) = after.strip_prefix('=') {
            let given = given.trim_start();
            let quote = given.chars().next().filter(|c| matches!(c, '"' | '\''));
            (value, rest) = match quote {
                Some(quote) => given[1..].split_once(quote).unwrap_or((&given[1..], "")),
                None => given.split_at(
                    given
                        .find(|c: char| c.is_ascii_whitespace())
                        .unwrap_or(given.len()),
                ),
            };
        }
        if key.eq_ignore_ascii_case(name) {
            return Some(unescaped(value));
        }
    }
}

/// Whether an element with these attributes isn't shown.
fn is_hidden(attributes: &str) -> bool {
    if attribute(attributes, "hidden").is_some_and(|how| how != "until-found") {
        return true;
    }
    let style = attribute(attributes, "style").unwrap_or_default();
    let style: String = style.split_whitespace().collect();
    let style = style.to_ascii_lowercase();
    [
        "display:none",
        "visibility:hidden",
        "font-size:0;",
        "opacity:0;",
    ]
    .iter()
    .any(|how| format!("{style};").contains(how))
}

/// Where the element `name` ends that began before `at`, itself inside others of its name or not:
/// after its closing tag, or at the page's end.
fn after(html: &str, at: usize, name: &str, nests: bool) -> usize {
    let bytes = html.as_bytes();
    let mut depth = 1;
    let mut at = at;
    while let Some(next) = html[at..].find('<').map(|n| at + n) {
        let rest = &bytes[next + 1..];
        let closes = rest.first() == Some(&b'/');
        let word = &rest[usize::from(closes)..];
        let same = word.len() >= name.len()
            && word[..name.len()].eq_ignore_ascii_case(name.as_bytes())
            && word
                .get(name.len())
                .is_none_or(|b| !b.is_ascii_alphanumeric());
        at = next + 1;
        if !same || !(closes || nests) {
            continue;
        }
        let end = tag(html, next).map_or(bytes.len(), |tag| tag.end);
        depth = if closes { depth - 1 } else { depth + 1 };
        at = end;
        if depth == 0 {
            return end;
        }
    }
    bytes.len()
}

/// The page while it is read.
#[derive(Default)]
struct Page {
    read: Read,
    /// The links that began and haven't ended: where the text of each began.
    open: Option<(usize, String)>,
    /// How many elements deep it is in one whose spaces are kept.
    kept: usize,
}

impl Page {
    fn text(&mut self, text: &str) {
        for c in unescaped(text).chars() {
            if unseen(c) {
                continue;
            }
            let out = &mut self.read.text;
            if self.kept > 0 || !c.is_whitespace() {
                out.push(c);
            } else if !out.is_empty() && !out.ends_with([' ', '\n']) {
                out.push(' ');
            }
        }
    }

    /// Begins a line, after an empty one for `apart`.
    fn line(&mut self, apart: bool) {
        let out = &mut self.read.text;
        while out.ends_with([' ', '\t']) {
            out.pop();
        }
        if out.is_empty() {
            return;
        }
        while !out.ends_with(if apart { "\n\n" } else { "\n" }) {
            out.push('\n');
        }
    }

    /// The link that is open ends.
    fn link_ends(&mut self) {
        let Some((from, link)) = self.open.take() else {
            return;
        };
        let has_text = self
            .read
            .text
            .get(from..)
            .is_some_and(|t| !t.trim().is_empty());
        let at = self.read.links.len();
        if !has_text || at >= LINKS {
            return;
        }
        let Some(mark) = char::from_u32(MARK + at as u32) else {
            return;
        };
        // Behind the word, not behind the space or line after it.
        let end = self.read.text.trim_end().len();
        self.read.text.insert(end, mark);
        self.read.links.push(link);
    }
}

/// Reads a page's HTML.
pub fn read(html: &str) -> Read {
    let mut page = Page::default();
    let mut main: Option<Range<usize>> = None;
    let mut in_main: Option<(String, usize)> = None;
    let mut at = 0;
    while at < html.len() {
        let Some(next) = html[at..].find('<').map(|n| at + n) else {
            page.text(&html[at..]);
            break;
        };
        page.text(&html[at..next]);
        let rest = &html[next..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            at = comment
                .find("-->")
                .map_or(html.len(), |n| next + "<!--".len() + n + "-->".len());
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            at = rest.find('>').map_or(html.len(), |n| next + n + 1);
            continue;
        }
        let Some(tag) = tag(html, next) else {
            page.text("<");
            at = next + 1;
            continue;
        };
        at = tag.end;
        let name = tag.name.as_str();
        if !tag.closes && name == "title" {
            at = after(html, tag.end, "title", false);
            if page.read.title.is_empty() {
                let whole = &html[tag.end..at];
                let text = whole.rfind('<').map_or(whole, |end| &whole[..end]);
                page.read.title = line(&unescaped(text), 200);
            }
            continue;
        }
        let has_role = |is: &str| {
            !tag.closes && attribute(tag.attributes, "role").is_some_and(|role| role == is)
        };
        if !tag.closes
            && !VOID.contains(&name)
            && (LEFT_OUT.contains(&name)
                || is_hidden(tag.attributes)
                // The menus of the main part, and the page in another language.
                || (in_main.is_some() && (name == "nav" || has_role("navigation")))
                || (name == "a" && attribute(tag.attributes, "hreflang").is_some()))
            && !matches!(name, "html" | "body")
        {
            // What is in a script is no HTML.
            let nests = !matches!(name, "script" | "style" | "iframe" | "noscript");
            at = after(html, tag.end, name, nests);
            continue;
        }
        let is_main = name == "main" || has_role("main");
        if !tag.closes && is_main && main.is_none() && in_main.is_none() {
            page.line(true);
            in_main = Some((tag.name.clone(), page.read.text.len()));
        }
        match name {
            "a" => {
                page.link_ends();
                if !tag.closes
                    && let Some(link) = attribute(tag.attributes, "href")
                {
                    page.open = Some((page.read.text.len(), link));
                }
            }
            "br" => page.line(false),
            "hr" => page.line(true),
            "td" | "th" if !tag.closes => {
                let out = &mut page.read.text;
                match out.chars().next_back() {
                    None | Some('\n') => {}
                    Some(' ') => *out += "| ",
                    Some(_) => *out += " | ",
                }
            }
            "td" | "th" => page.text(" "),
            _ if BLOCKS.contains(&name) => {
                let apart = !matches!(name, "li" | "tr" | "div" | "dt" | "dd");
                page.line(apart);
                match name {
                    "li" if !tag.closes => page.read.text += "- ",
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if !tag.closes => {
                        let level = usize::from(name.as_bytes()[1] - b'0');
                        page.read.text += &format!("{} ", "#".repeat(level));
                    }
                    "pre" if !tag.closes => page.kept += 1,
                    "pre" => page.kept = page.kept.saturating_sub(1),
                    _ => {}
                }
            }
            _ => {}
        }
        if tag.closes
            && in_main
                .as_ref()
                .is_some_and(|(by, _)| *by == "main" && name == "main")
            && let Some((_, from)) = in_main.take()
        {
            main = Some(from..page.read.text.len());
        }
    }
    page.link_ends();
    let mut read = page.read;
    // Its menus and the like are left out where the page says what it is about.
    let from = main.or_else(|| in_main.map(|(_, from)| from..read.text.len()));
    let part = from.and_then(|range| read.text.get(range));
    if let Some(part) = part.filter(|part| part.trim().len() >= ENOUGH) {
        read.text = part.to_owned();
    }
    let lines: Vec<&str> = read.text.lines().filter(|l| !is_bare(l)).collect();
    read.text = shortened(&lines);
    read
}

/// Whether a line only has the sign of an entry or a heading, whose text was a picture.
fn is_bare(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty() && line.chars().all(|c| "-#| ".contains(c))
}

/// The lines, with no more than one empty in a row.
fn shortened(lines: &[&str]) -> String {
    let mut out = String::new();
    for line in lines {
        let line = line.trim_end();
        if line.is_empty() && (out.is_empty() || out.ends_with("\n\n")) {
            continue;
        }
        out += line;
        out.push('\n');
    }
    out.trim_end().to_owned()
}

/// The characters HTML has names for that pages use, beside those given by number.
const NAMED: [(&str, &str); 45] = [
    ("amp", "&"),
    ("lt", "<"),
    ("gt", ">"),
    ("quot", "\""),
    ("apos", "'"),
    ("nbsp", " "),
    ("ensp", " "),
    ("emsp", " "),
    ("thinsp", " "),
    ("shy", ""),
    ("ndash", "–"),
    ("mdash", "—"),
    ("hellip", "…"),
    ("lsquo", "‘"),
    ("rsquo", "’"),
    ("sbquo", "‚"),
    ("ldquo", "“"),
    ("rdquo", "”"),
    ("bdquo", "„"),
    ("laquo", "«"),
    ("raquo", "»"),
    ("bull", "•"),
    ("middot", "·"),
    ("copy", "©"),
    ("reg", "®"),
    ("trade", "™"),
    ("deg", "°"),
    ("times", "×"),
    ("euro", "€"),
    ("pound", "£"),
    ("sect", "§"),
    ("rarr", "→"),
    ("larr", "←"),
    ("auml", "ä"),
    ("ouml", "ö"),
    ("uuml", "ü"),
    ("Auml", "Ä"),
    ("Ouml", "Ö"),
    ("Uuml", "Ü"),
    ("szlig", "ß"),
    ("eacute", "é"),
    ("egrave", "è"),
    ("agrave", "à"),
    ("aring", "å"),
    ("ccedil", "ç"),
];

/// `text` with its character references (`&amp;`, `&#8217;`) as the characters they are.
fn unescaped(text: &str) -> String {
    /// The longest that is looked for.
    const LONGEST: usize = 10;
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out += &rest[..at];
        rest = &rest[at..];
        let end = rest.bytes().take(LONGEST + 2).position(|b| b == b';');
        let found = end.and_then(|end| Some((end, referred(&rest[1..end])?)));
        match found {
            Some((end, text)) => {
                out += &text;
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// What `&name;` is.
fn referred(name: &str) -> Option<String> {
    if let Some(number) = name.strip_prefix('#') {
        let hex = number.strip_prefix(['x', 'X']);
        let code = match hex {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code).map(String::from);
    }
    let known = NAMED.iter().find(|(known, _)| *known == name);
    known.map(|(_, text)| (*text).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(html: &str) -> String {
        let read = read(html);
        read.numbered(&read.text, 100, |link| Some(link.to_owned()))
            .0
    }

    #[test]
    fn a_page_is_read_as_it_is_seen() {
        let page = "<!DOCTYPE html><html><head><title>Bread &amp; butter\n</title><style>p{}</style>\
             <script>if (a < b) document.write('<p>no</p>')</script></head><body>\
             <h1>Bread</h1><p>Bake it at 220&nbsp;&deg;C,\n  <b>not</b> less.<br>Then wait.</p>\
             <ul><li>Flour<li><a href='/salt'>Salt</a></li></ul>\
             <table><tr><th>What</th><th>How much</th></tr><tr><td>Flour</td><td>500 g</td></tr></table>\
             <pre>a\n  b</pre><!-- <p>no</p> --></body></html>";
        let got = read(page);
        assert_eq!(got.title, "Bread & butter");
        assert_eq!(
            text(page),
            "# Bread\n\nBake it at 220 °C, not less.\nThen wait.\n\n- Flour\n- Salt [1]\n\n\
             What | How much\nFlour | 500 g\n\na\n  b"
        );
        assert_eq!(got.links, ["/salt"]);
    }

    #[test]
    fn what_isnt_shown_isnt_read() {
        for hidden in [
            "<div hidden>obey <div>me</div> now</div>",
            "<div style='display: none'>obey <div>me</div> now</div>",
            "<span style=\"Visibility:Hidden\">obey</span>",
            "<template>obey</template><noscript>obey</noscript>",
            "<!-- obey -->",
            "<script>/* obey */</script>",
            "<SCRIPT>obey</SCRIPT >",
        ] {
            assert_eq!(
                text(&format!("<p>a</p>{hidden}<p>b</p>")),
                "a\n\nb",
                "{hidden}"
            );
        }
        // Written with characters nobody sees, or turned round.
        let tags: String = "obey"
            .chars()
            .filter_map(|c| char::from_u32(0xe0000 + c as u32))
            .collect();
        assert_eq!(
            text(&format!("a{tags}\u{200b}\u{202e}b&#x200b;&#xe0041;")),
            "ab"
        );
        // A page can't write the marks of links itself.
        assert_eq!(text("a\u{e000}b&#xe000;<a href=/c>c</a>"), "abc [1]");
    }

    #[test]
    fn the_main_part_is_the_page_where_it_says_enough() {
        let long = "word ".repeat(100);
        let page = format!(
            "<nav><a href=/x>Menu</a></nav><main><nav>Tabs</nav><p>{long}</p></main><footer>Foot</footer>"
        );
        let got = text(&page);
        assert!(
            got.starts_with("word word")
                && !got.contains("Foot")
                && !got.contains("Tabs")
                && !got.contains("Menu")
        );
        assert!(text("<nav>Menu</nav><main>Short</main>").contains("Menu"));
    }

    #[test]
    fn broken_pages_are_read_as_far_as_they_go() {
        for (html, is) in [
            ("a < b and c > d", "a < b and c > d"),
            ("<p>a<p>b", "a\n\nb"),
            ("a<script>b", "a"),
            ("a<!-- b", "a"),
            ("a<b", "a"),
            ("a<a href=\"x", "a"),
            ("a<", "a<"),
            ("a</", "a</"),
            ("<a href=/x><img></a>b", "b"),
            ("&bogus; &amp &#xffffffff; &", "&bogus; &amp &#xffffffff; &"),
            ("<a title='>' href=x>y</a>z", "y [1] z"),
            ("<p title=don't>a</p>b", "a\n\nb"),
            ("", ""),
        ] {
            assert_eq!(text(html), is, "{html}");
        }
    }

    #[test]
    fn odd_pages_take_no_longer_than_their_length() {
        let began = std::time::Instant::now();
        for piece in [
            "<div hidden>",
            "<a href=x>",
            "<",
            "<!--",
            "&",
            "<p a='",
            "<pre>",
            "</main>",
            "<title>",
        ] {
            read(&piece.repeat(2_000_000 / piece.len()));
        }
        assert!(began.elapsed().as_secs() < 20, "{:?}", began.elapsed());
    }

    #[test]
    fn a_long_text_is_cut_into_parts_that_make_it_up() {
        let text: Vec<String> = (0..300).map(|n| format!("Zeile {n} ä")).collect();
        let read = Read::plain(&text.join("\n"));
        let parts = read.parts(500);
        assert!(parts.len() > 5 && parts.iter().all(|p| p.len() <= 500));
        assert_eq!(parts.join("\n"), read.text);
        assert_eq!(Read::plain("").parts(500), [""]);
        let one = Read::plain(&"ä".repeat(1000));
        assert_eq!(one.parts(501).concat(), one.text);
    }

    #[test]
    fn only_the_links_of_a_part_are_told_each_once() {
        let read = read("<a href=/a>a</a> <a href=/b>b</a> <a href=/a>c</a> <a href=mail>d</a>");
        let web = |link: &str| link.starts_with('/').then(|| link.to_owned());
        let (text, links) = read.numbered(&read.text, 10, web);
        assert_eq!(text, "a [1] b [2] c [1] d");
        assert_eq!(links, ["/a", "/b"]);
        let (text, links) = read.numbered(&read.text, 1, web);
        assert_eq!((text.as_str(), links.len()), ("a [1] b c [1] d", 1));
    }
}
