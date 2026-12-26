//! Arch's news, which now and then say what is to be done by hand before an upgrade: their feed, as it is published.
//!
//! Which of them that is isn't marked in the feed, and isn't guessed here. There are about ten a year, so those since the
//! last upgrade are few enough to be read by the person themselves.

use quick_xml::Reader;
use quick_xml::events::Event;

/// Where the feed is, and what every item's page begins with.
pub const FEED: &str = "https://archlinux.org/feeds/news/";
const PAGES: &str = "https://archlinux.org/news/";
/// The most of a title that is kept.
const MAX_TITLE: usize = 200;

/// An item of the feed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    pub title: String,
    pub link: String,
    /// When it was published, as mail has it: `Thu, 24 Dec 2026 19:10:55 +0000`.
    pub published: String,
}

/// The items of the feed, the newest first. One without a title or with a page elsewhere is left out.
pub fn read(feed: &[u8]) -> Result<Vec<Item>, String> {
    let mut reader = Reader::from_reader(feed);
    let (mut buffer, mut all) = (Vec::new(), Vec::new());
    let mut item: Option<Item> = None;
    let mut text = String::new();
    loop {
        buffer.clear();
        let event = reader.read_event_into(&mut buffer);
        match event.map_err(|e| format!("Arch's news can't be read: {e}"))? {
            Event::Start(tag) => {
                text.clear();
                if tag.name().as_ref() == b"item" {
                    item = Some(Item::default());
                }
            }
            Event::Text(part) => text += &part.decode().map_err(|e| e.to_string())?,
            Event::CData(part) => text += &part.decode().map_err(|e| e.to_string())?,
            Event::GeneralRef(entity) => match entity.resolve_char_ref() {
                Ok(Some(c)) => text.push(c),
                _ => text.push_str(match entity.decode().as_deref() {
                    Ok("amp") => "&",
                    Ok("lt") => "<",
                    Ok("gt") => ">",
                    Ok("quot") => "\"",
                    Ok("apos") => "'",
                    _ => " ",
                }),
            },
            Event::End(tag) => {
                let said = std::mem::take(&mut text);
                let Some(now) = &mut item else { continue };
                match tag.name().as_ref() {
                    b"title" => now.title = said.trim().chars().take(MAX_TITLE).collect(),
                    b"link" => now.link = said.trim().to_owned(),
                    b"pubDate" => now.published = said.trim().to_owned(),
                    b"item" => {
                        let done = item.take();
                        all.extend(
                            done.filter(|i| !i.title.is_empty() && i.link.starts_with(PAGES)),
                        );
                    }
                    _ => {}
                }
            }
            Event::Eof => return Ok(all),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_items_are_read_with_their_pages() {
        let feed = r#"<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0"><channel><title>Arch Linux: Recent news updates</title><link>https://archlinux.org/news/</link>
<item><title>linux-firmware &gt;= 2 &amp; you</title><link>https://archlinux.org/news/one/</link>
<description>&lt;p&gt;Run &lt;code&gt;x&lt;/code&gt;&lt;/p&gt;</description><pubDate>Sat, 21 Jun 2025 23:09:08 +0000</pubDate></item>
<item><title>Elsewhere</title><link>https://example.com/news/</link></item>
<item><title></title><link>https://archlinux.org/news/two/</link></item></channel></rss>"#;
        let items = read(feed.as_bytes()).unwrap();
        assert_eq!(
            items,
            [Item {
                title: "linux-firmware >= 2 & you".into(),
                link: "https://archlinux.org/news/one/".into(),
                published: "Sat, 21 Jun 2025 23:09:08 +0000".into(),
            }]
        );
        assert!(read(b"<rss><channel></item></rss>").is_err());
        assert_eq!(read(b"").unwrap(), []);
    }
}
