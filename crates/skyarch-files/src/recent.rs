//! Recently used files, as GTK apps record them in `$XDG_DATA_HOME/recently-used.xbel` (the
//! freedesktop.org desktop bookmark format), and the newest files in the Downloads directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::{Found, kind_of};

/// A file an app opened or saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recent {
    pub path: PathBuf,
    /// When it was last opened or changed, as the list says: `2026-12-20T20:05:00.123456Z`.
    pub when: String,
    /// The apps that used it, by the names they gave.
    pub apps: Vec<String>,
}

/// The recently used files, most recent first, those that still exist.
pub fn recently_used() -> Vec<Recent> {
    let Some(path) = data_home().map(|d| d.join("recently-used.xbel")) else {
        return Vec::new();
    };
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut list = parse_xbel(&text);
    list.retain(|r| r.path.exists());
    list
}

/// The bookmarks of an XBEL document, most recent first. Only what skyarch needs: each
/// `<bookmark>`'s `href` (a `file://` URI), its `visited` or `modified` time, and the names of
/// the `<bookmark:application>`s inside it.
pub fn parse_xbel(text: &str) -> Vec<Recent> {
    let mut list = Vec::new();
    for chunk in text.split("<bookmark ").skip(1) {
        let Some(head) = chunk.split('>').next() else {
            continue;
        };
        let Some(path) = attribute(head, "href").and_then(|href| file_path(&href)) else {
            continue;
        };
        let when = ["visited", "modified", "added"]
            .iter()
            .filter_map(|name| attribute(head, name))
            .max()
            .unwrap_or_default();
        let body = chunk.split("</bookmark>").next().unwrap_or("");
        let apps = body
            .split("<bookmark:application ")
            .skip(1)
            .filter_map(|app| attribute(app.split('>').next()?, "name"))
            .collect();
        list.push(Recent { path, when, apps });
    }
    // ISO 8601 times in UTC sort as text.
    list.sort_by(|a, b| b.when.cmp(&a.when));
    list
}

/// The newest files directly in the Downloads directory, newest first.
pub fn downloads(limit: usize) -> Vec<Found> {
    let Some(dir) = user_dir("DOWNLOAD") else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut found: Vec<Found> = entries
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| {
            let metadata = e.metadata().ok().filter(|m| m.is_file())?;
            let path = e.path();
            Some(Found {
                kind: kind_of(&path),
                path,
                size: metadata.len(),
                modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                line: None,
                contents: None,
            })
        })
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.modified));
    found.truncate(limit);
    found
}

/// An XDG user directory (`DOWNLOAD`, `DOCUMENTS`, `PICTURES`…) from `user-dirs.dirs`, or
/// `~/Downloads` and the like when it isn't set.
pub fn user_dir(name: &str) -> Option<PathBuf> {
    let home = crate::home()?;
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let key = format!("XDG_{name}_DIR=");
    let set = fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|l| l.trim().strip_prefix(&key).map(str::to_owned))
        })
        .map(|value| {
            let value = value.trim_matches('"');
            match value.strip_prefix("$HOME") {
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None => PathBuf::from(value),
            }
        });
    set.or_else(|| {
        let default = match name {
            "DOWNLOAD" => "Downloads",
            "DOCUMENTS" => "Documents",
            "PICTURES" => "Pictures",
            "MUSIC" => "Music",
            "VIDEOS" => "Videos",
            "DESKTOP" => "Desktop",
            _ => return None,
        };
        Some(home.join(default))
    })
}

fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| crate::home().map(|h| h.join(".local/share")))
}

/// An attribute's value in an XML start tag, with the entities XBEL uses decoded.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let start = tag
        .find(&format!(" {name}=\""))
        .map(|i| i + name.len() + 3)
        .or_else(|| {
            tag.starts_with(&format!("{name}=\""))
                .then_some(name.len() + 2)
        })?;
    let value = &tag[start..];
    let value = &value[..value.find('"')?];
    Some(
        value
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&"),
    )
}

/// The path a `file://` URI names, percent-decoded.
fn file_path(uri: &str) -> Option<PathBuf> {
    let encoded = uri.strip_prefix("file://")?;
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(byte) = encoded
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            decoded.push(byte);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    use std::os::unix::ffi::OsStringExt;
    let path = PathBuf::from(std::ffi::OsString::from_vec(decoded));
    Path::new(&path).is_absolute().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_gtk_recently_used() {
        let xbel = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0" xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks">
  <bookmark href="file:///home/u/Documents/Budget%202027.ods" added="2026-12-01T10:00:00.000000Z" modified="2026-12-18T09:00:00.000000Z" visited="2026-12-19T08:00:00.000000Z">
    <info><metadata owner="http://freedesktop.org">
      <mime:mime-type type="application/vnd.oasis.opendocument.spreadsheet"/>
      <bookmark:applications>
        <bookmark:application name="LibreOffice Calc" exec="&apos;soffice&apos; %u" modified="2026-12-19T08:00:00Z" count="3"/>
      </bookmark:applications>
    </metadata></info>
  </bookmark>
  <bookmark href="file:///home/u/notes%20%26%20ideas.md" added="2026-12-20T07:00:00.000000Z" modified="2026-12-20T07:00:00.000000Z" visited="2026-12-20T07:00:00.000000Z">
    <info><metadata owner="http://freedesktop.org">
      <bookmark:applications>
        <bookmark:application name="Text Editor" exec="gnome-text-editor %u" count="1"/>
      </bookmark:applications>
    </metadata></info>
  </bookmark>
  <bookmark href="https://example.com/" added="2026-12-20T09:00:00Z"/>
</xbel>"#;
        let list = parse_xbel(xbel);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].path, PathBuf::from("/home/u/notes & ideas.md"));
        assert_eq!(list[0].apps, ["Text Editor"]);
        assert_eq!(
            list[1].path,
            PathBuf::from("/home/u/Documents/Budget 2027.ods")
        );
        assert_eq!(list[1].when, "2026-12-19T08:00:00.000000Z");
        assert_eq!(list[1].apps, ["LibreOffice Calc"]);
    }
}
