//! Queries in words, as the model and the command line give them: sizes (`10M`), ages (`2d`) and
//! whole requests ("pdf invoices in downloads from this week containing paid").

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use crate::kinds::kind_named;
use crate::recent::user_dir;
use crate::{Query, home};

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

/// A size such as `500`, `64k`, `10M` or `2G` (powers of 1024), in bytes.
pub fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim().to_lowercase();
    let text = text.strip_suffix('b').unwrap_or(&text);
    let (number, unit) = match text.char_indices().find(|(_, c)| c.is_alphabetic()) {
        Some((i, _)) => (&text[..i], &text[i..]),
        None => (text, ""),
    };
    let unit: u64 = match unit {
        "" => 1,
        "k" | "ki" => 1 << 10,
        "m" | "mi" => 1 << 20,
        "g" | "gi" => 1 << 30,
        _ => return None,
    };
    let number: f64 = number.trim().parse().ok().filter(|n: &f64| *n >= 0.0)?;
    Some((number * unit as f64) as u64)
}

/// An age such as `30m`, `6h`, `2d`, `3w`, or `today`, `yesterday`, `week`, `month`, `year`.
pub fn parse_age(text: &str) -> Option<Duration> {
    let text = text.trim().to_lowercase();
    let named = match text.as_str() {
        "today" => Some(DAY),
        "yesterday" => Some(2 * DAY),
        "week" => Some(7 * DAY),
        "month" => Some(31 * DAY),
        "year" => Some(365 * DAY),
        _ => None,
    };
    if let Some(seconds) = named {
        return Some(Duration::from_secs(seconds));
    }
    let unit = text.chars().last()?;
    let number: u64 = text[..text.len() - unit.len_utf8()].parse().ok()?;
    let seconds = match unit {
        'm' => 60,
        'h' => HOUR,
        'd' => DAY,
        'w' => 7 * DAY,
        _ => return None,
    };
    Some(Duration::from_secs(number * seconds))
}

/// How long before `now`, roughly: "just now", "5 min ago", "3 h ago", "12 days ago".
pub fn human_age(time: SystemTime, now: SystemTime) -> String {
    let seconds = now.duration_since(time).map(|d| d.as_secs()).unwrap_or(0);
    match seconds {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86_400 => format!("{} h ago", seconds / 3600),
        86_400..172_800 => "1 day ago".into(),
        _ => format!("{} days ago", seconds / 86_400),
    }
}

/// A size in bytes, as people read it: "512 B", "64 KiB", "1.5 MiB".
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// Folders people name: "in downloads".
const FOLDERS: [(&str, &str); 8] = [
    ("downloads", "DOWNLOAD"),
    ("download", "DOWNLOAD"),
    ("documents", "DOCUMENTS"),
    ("pictures", "PICTURES"),
    ("desktop", "DESKTOP"),
    ("music", "MUSIC"),
    ("videos", "VIDEOS"),
    ("home", "HOME"),
];

/// Times people name: "from this week".
const TIMES: [(&str, u64); 8] = [
    ("today", DAY),
    ("yesterday", 2 * DAY),
    ("recent", 7 * DAY),
    ("recently", 7 * DAY),
    ("week", 7 * DAY),
    ("month", 31 * DAY),
    ("year", 365 * DAY),
    ("latest", 31 * DAY),
];

/// Words that carry nothing for a file search.
const FILLER: [&str; 22] = [
    "a", "an", "the", "my", "in", "from", "of", "this", "last", "that", "files", "file", "folder",
    "i", "me", "with", "named", "called", "on", "and", "or", "for",
];

/// A query from words, as the model writes a lookup: kinds (`pdf`, `photos`), folders
/// (`downloads`), times (`today`, `this week`), `containing` followed by text, and the rest as
/// words of the name. Folder words are kept as name words too when no such folder exists.
pub fn query_from_words(text: &str, now: SystemTime) -> Query {
    let mut query = Query::default();
    let (text, contains) = match text.to_lowercase().split_once("containing") {
        Some((before, after)) => (
            before.to_owned(),
            Some(after.trim().trim_matches('"').to_owned()),
        ),
        None => (text.to_lowercase(), None),
    };
    query.contains = contains.filter(|c| !c.is_empty());
    let mut name = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || c == ',') {
        let word = word.trim_matches(|c: char| {
            !c.is_alphanumeric() && c != '*' && c != '.' && c != '-' && c != '_'
        });
        if word.is_empty() || FILLER.contains(&word) {
            continue;
        }
        if let Some(kind) = kind_named(word) {
            query.kinds.push(kind.to_owned());
            continue;
        }
        if let Some((_, seconds)) = TIMES.iter().find(|(w, _)| *w == word) {
            let since = now - Duration::from_secs(*seconds);
            query.modified_since = Some(query.modified_since.map_or(since, |s| s.max(since)));
            continue;
        }
        if let Some((_, dir)) = FOLDERS.iter().find(|(w, _)| *w == word) {
            let path: Option<PathBuf> = if *dir == "HOME" {
                home()
            } else {
                user_dir(dir)
            };
            if let Some(path) = path.filter(|p| p.is_dir()) {
                query.roots.push(path);
                continue;
            }
        }
        name.push(word.to_owned());
    }
    if !name.is_empty() {
        query.name = Some(name.join(" "));
    }
    query
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_ages() {
        assert_eq!(parse_size("500"), Some(500));
        assert_eq!(parse_size("64k"), Some(65_536));
        assert_eq!(parse_size("1.5M"), Some(1_572_864));
        assert_eq!(parse_size("2GB"), Some(2 << 30));
        assert_eq!(parse_size("lots"), None);
        assert_eq!(parse_age("2d"), Some(Duration::from_secs(2 * DAY)));
        assert_eq!(parse_age("30m"), Some(Duration::from_secs(1800)));
        assert_eq!(parse_age("Today"), Some(Duration::from_secs(DAY)));
        assert_eq!(parse_age("soon"), None);
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1_572_864), "1.5 MiB");
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100 * DAY);
        assert_eq!(human_age(now - Duration::from_secs(300), now), "5 min ago");
        assert_eq!(
            human_age(now - Duration::from_secs(3 * DAY), now),
            "3 days ago"
        );
    }

    #[test]
    fn a_request_in_words() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000 * DAY);
        let q = query_from_words(
            "my PDF invoices from this week containing \"paid in full\"",
            now,
        );
        assert_eq!(q.kinds, ["pdf"]);
        assert_eq!(q.name.as_deref(), Some("invoices"));
        assert_eq!(q.modified_since, Some(now - Duration::from_secs(7 * DAY)));
        assert_eq!(q.contains.as_deref(), Some("paid in full"));
        let q = query_from_words("photos today", now);
        assert_eq!(q.kinds, ["image"]);
        assert_eq!(q.name, None);
        let q = query_from_words("*.odt", now);
        assert_eq!(q.name.as_deref(), Some("*.odt"));
    }
}
