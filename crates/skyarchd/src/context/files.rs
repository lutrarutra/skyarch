//! The user's files: what was just downloaded or recently opened, and a search by name, kind,
//! folder, age and content (see `skyarch-files`). File names are the user's own content, so
//! every line is labelled sensitive. That keeps nothing back: a model on the internet gets them too.

use std::path::Path;
use std::time::{Duration, SystemTime};

use skyarch_files::recent::{Recent, downloads, recently_used};
use skyarch_files::{Found, human_age, human_size, query_from_words, read_text, search};

use super::{Line, Provider, World, has_phrase};

/// How long a lookup may search.
const SEARCH_TIME: Duration = Duration::from_secs(2);
/// How many files an injected line names.
const INJECTED_FILES: usize = 3;
/// How much of a file `read` gives: characters, and lines.
const READ_CHARS: usize = 2000;
const READ_LINES: usize = 40;

#[derive(Debug)]
pub struct Files;

impl Provider for Files {
    fn name(&self) -> &'static str {
        "files"
    }

    fn about(&self) -> &'static str {
        "the user's files by name, kind (pdf, image, document…), folder (downloads, documents…), \
         age (today, week) or containing some text; newest first. A name finds folders too, \
         with how many files they hold"
    }

    /// "the PDF I just downloaded" brings the newest downloads; "the file I was working on" the
    /// recently used ones.
    fn inject(&self, world: &World<'_>, words: &[String]) -> Vec<Line> {
        let mut lines = Vec::new();
        if ["download", "downloads", "downloaded"]
            .iter()
            .any(|w| has_phrase(words, w))
        {
            let newest: Vec<String> = downloads(INJECTED_FILES)
                .iter()
                .map(|f| brief(f, world.now))
                .collect();
            if !newest.is_empty() {
                lines.push(sensitive(format!(
                    "Newest in Downloads: {}",
                    newest.join("; ")
                )));
            }
        }
        let recent = [
            "recent",
            "recently",
            "working on",
            "last opened",
            "was editing",
        ]
        .iter()
        .any(|w| has_phrase(words, w));
        if recent {
            let used: Vec<String> = recently_used()
                .iter()
                .take(INJECTED_FILES)
                .map(used)
                .collect();
            if !used.is_empty() {
                lines.push(sensitive(format!(
                    "Recently used files: {}",
                    used.join("; ")
                )));
            }
        }
        lines
    }

    fn lookup(&self, world: &World<'_>, query: &str) -> Vec<Line> {
        let mut query = query_from_words(query, world.now);
        query.limit = super::MAX_LOOKED_UP;
        query.time_limit = SEARCH_TIME;
        let results = match search(&query) {
            Ok(results) => results,
            Err(e) => return vec![Line::new(self.name(), format!("can't search: {e}"))],
        };
        let mut lines: Vec<Line> = results
            .found
            .iter()
            .map(|f| sensitive(full(f, world.now)))
            .collect();
        if results.more > 0 {
            lines.push(Line::new(
                self.name(),
                format!("({} more: narrow the query)", results.more),
            ));
        }
        if !results.complete {
            lines.push(Line::new(self.name(), "(the search ran out of time)"));
        }
        lines
    }
}

/// The text of a file, so the model needn't open a terminal or an app to read it.
#[derive(Debug)]
pub struct Read;

impl Provider for Read {
    fn name(&self) -> &'static str {
        "read"
    }

    fn about(&self) -> &'static str {
        "the beginning of a text file in the user's home, by its path as files gives it"
    }

    fn lookup(&self, _world: &World<'_>, query: &str) -> Vec<Line> {
        match read_text(query, READ_CHARS) {
            Ok((path, text, more)) => {
                let mut lines = vec![sensitive(format!("{}:", shown(&path)))];
                lines.extend(
                    text.lines()
                        .filter(|l| !l.trim().is_empty())
                        .take(READ_LINES)
                        .map(|l| sensitive(l.to_owned())),
                );
                if more {
                    lines.push(Line::new(self.name(), "(the file goes on)"));
                }
                lines
            }
            Err(e) => vec![Line::new(self.name(), format!("can't read it: {e}"))],
        }
    }

    fn max_lines(&self) -> usize {
        READ_LINES + 2
    }
}

fn sensitive(text: String) -> Line {
    let mut line = Line::new("files", text);
    line.sensitive = true;
    line
}

/// A path as people read it: `~/Downloads/report.pdf`.
pub(crate) fn shown(path: &Path) -> String {
    match skyarch_files::home().and_then(|home| path.strip_prefix(home).ok().map(Path::to_owned)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// "report.pdf (1.2 MiB, 5 min ago)".
fn brief(f: &Found, now: SystemTime) -> String {
    let name = f
        .path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    format!(
        "{name} ({}, {})",
        human_size(f.size),
        human_age(f.modified, now)
    )
}

/// "~/Downloads/report.pdf: pdf, 1.2 MiB, modified 5 min ago; line 3: …".
fn full(f: &Found, now: SystemTime) -> String {
    let mut text = format!("{}: ", shown(&f.path));
    if let Some(c) = &f.contents {
        text += &format!(
            "folder of {} and {}",
            count(c.files, "file"),
            count(c.folders, "folder")
        );
        if c.hidden > 0 {
            text += &format!(" ({} hidden)", c.hidden);
        }
        text += &format!(", modified {}", human_age(f.modified, now));
        return text;
    }
    if let Some(kind) = f.kind {
        text += &format!("{kind}, ");
    }
    text += &format!(
        "{}, modified {}",
        human_size(f.size),
        human_age(f.modified, now)
    );
    if let Some((number, line)) = &f.line {
        text += &format!("; line {number}: {line}");
    }
    text
}

/// "1 file", "3 files".
fn count(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

/// "~/notes.md (Text Editor)".
fn used(recent: &Recent) -> String {
    match recent.apps.first() {
        Some(app) => format!("{} ({app})", shown(&recent.path)),
        None => shown(&recent.path),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn files_in_words() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100 * 86_400);
        let found = Found {
            path: PathBuf::from("/srv/report.pdf"),
            kind: Some("pdf"),
            size: 1_572_864,
            modified: now - Duration::from_secs(300),
            line: Some((3, "Total: 42".into())),
            contents: None,
        };
        assert_eq!(brief(&found, now), "report.pdf (1.5 MiB, 5 min ago)");
        assert_eq!(
            full(&found, now),
            "/srv/report.pdf: pdf, 1.5 MiB, modified 5 min ago; line 3: Total: 42"
        );
        assert!(sensitive("x".into()).sensitive);
        let folder = Found {
            path: PathBuf::from("/srv/photos"),
            kind: Some("folder"),
            size: 0,
            modified: now - Duration::from_secs(300),
            line: None,
            contents: Some(skyarch_files::Contents {
                files: 12,
                folders: 1,
                hidden: 2,
            }),
        };
        assert_eq!(
            full(&folder, now),
            "/srv/photos: folder of 12 files and 1 folder (2 hidden), modified 5 min ago"
        );
    }
}
