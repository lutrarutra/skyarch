//! Finding the user's files: by name, kind, age, size and content, newest first.
//!
//! Built on ripgrep's own crates, in the process: `ignore` walks the directories (in parallel,
//! skipping what `.gitignore` files and hidden directories hide), `grep-searcher` and
//! `grep-regex` search contents. Each result carries its size and modification time, read during
//! the walk. A search has a time limit: on a slow disk it returns what it found so far, and says
//! so.
//!
//! Places that hold secrets or other programs' data (`~/.ssh`, `~/.gnupg`, keyrings, browser
//! profiles, caches) are never searched, hidden or not.

mod kinds;
pub mod recent;
mod words;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use globset::{GlobBuilder, GlobMatcher};
use grep_regex::RegexMatcherBuilder;
use grep_searcher::sinks::Lossy;
use grep_searcher::{BinaryDetection, SearcherBuilder};
use ignore::{WalkBuilder, WalkState};

pub use kinds::{KINDS, kind_named, kind_of};
pub use words::{human_age, human_size, parse_age, parse_size, query_from_words};

/// Files bigger than this are not searched for content.
const MAX_CONTENT_SIZE: u64 = 16 * 1024 * 1024;
/// The longest matching line kept, in characters.
const MAX_LINE: usize = 160;
/// The most files a search collects before sorting; past it, only counted.
const MAX_COLLECTED: usize = 20_000;

/// Directories under home that are never searched: secrets and other programs' data.
const NEVER: [&str; 19] = [
    ".ssh",
    ".gnupg",
    ".pki",
    ".password-store",
    ".local/share/keyrings",
    ".local/share/skyarch/claude-code",
    ".local/share/skyarch/codex",
    ".local/share/skyarch/pi",
    ".local/share/skyarch/opencode",
    // Its sign-in is a file there.
    ".local/share/skyarch/antigravity",
    ".mozilla",
    ".config/chromium",
    ".config/google-chrome",
    ".config/BraveSoftware",
    ".cache",
    ".local/share/Trash",
    ".cargo/registry",
    "go/pkg",
    "snap",
];

/// Directories never searched wherever they are: other programs' dependencies, not the user's.
const NEVER_NAMED: [&str; 4] = ["node_modules", "__pycache__", "site-packages", ".git"];

/// What to look for. Every field given must hold for a file to be found.
#[derive(Debug, Clone)]
pub struct Query {
    /// Where to look: directories, searched with everything under them. Empty means home.
    pub roots: Vec<PathBuf>,
    /// The file's name: a glob such as `*.pdf` or `report-??.odt` when it has `*`, `?` or `[`;
    /// otherwise words that must all be in the name. Case is ignored.
    pub name: Option<String>,
    /// Kinds of file (see [`KINDS`]: `document`, `image`, `pdf`…) or ripgrep's file types (`rust`,
    /// `py`…). Any of them.
    pub kinds: Vec<String>,
    /// Text the file contains, case ignored. Binary files never match.
    pub contains: Option<String>,
    /// Modified at or after this.
    pub modified_since: Option<SystemTime>,
    /// Size bounds, in bytes.
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    /// Also look in hidden directories and files (never in the places in `NEVER`).
    pub hidden: bool,
    /// The most results returned.
    pub limit: usize,
    /// The longest the search may take.
    pub time_limit: Duration,
}

impl Default for Query {
    fn default() -> Query {
        Query {
            roots: Vec::new(),
            name: None,
            kinds: Vec::new(),
            contains: None,
            modified_since: None,
            min_size: None,
            max_size: None,
            hidden: false,
            limit: 20,
            time_limit: Duration::from_secs(3),
        }
    }
}

/// A file found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    /// Its kind, by its extension (see [`KINDS`]), if it is one of them.
    pub kind: Option<&'static str>,
    /// In bytes.
    pub size: u64,
    pub modified: SystemTime,
    /// For a content search: the first matching line's number and text.
    pub line: Option<(u64, String)>,
    /// For a folder (its kind `folder`): what it holds, not counting what's in its folders.
    pub contents: Option<Contents>,
}

/// What a folder holds directly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Contents {
    pub files: usize,
    pub folders: usize,
    /// Hidden files and folders (a name starting with `.`), counted apart from the others.
    pub hidden: usize,
}

/// What a search found.
#[derive(Debug, Clone, Default)]
pub struct Results {
    /// The newest first, at most the query's limit.
    pub found: Vec<Found>,
    /// How many more matched.
    pub more: usize,
    /// Whether every directory was searched: false when the time limit cut it short.
    pub complete: bool,
    pub took: Duration,
}

/// Why a query can't run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryError(pub String);

impl std::fmt::Display for QueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for QueryError {}

/// The beginning of a text file: at most `max_chars` characters, and whether there is more.
/// Only files under home, outside the places never searched; binary files are refused. A path
/// may start with `~/`.
pub fn read_text(path: &str, max_chars: usize) -> Result<(PathBuf, String, bool), QueryError> {
    let home = home().ok_or_else(|| QueryError("no home directory".into()))?;
    read_text_in(&home, path, max_chars)
}

fn read_text_in(
    home: &Path,
    path: &str,
    max_chars: usize,
) -> Result<(PathBuf, String, bool), QueryError> {
    use std::io::Read;
    let home = home
        .canonicalize()
        .map_err(|e| QueryError(format!("home: {e}")))?;
    let given = path.trim();
    let path = match given.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(given),
    };
    let private = is_private;
    // Checked as written too, before anything is looked at: whether a private file exists is
    // private.
    if path.strip_prefix(&home).is_ok_and(private) {
        return Err(QueryError(format!("{given}: that place is private")));
    }
    let path = path
        .canonicalize()
        .map_err(|e| QueryError(format!("{given}: {e}")))?;
    let inside = path.strip_prefix(&home).map_err(|_| {
        QueryError(format!(
            "{given}: only files in the home directory can be read"
        ))
    })?;
    if private(inside) {
        return Err(QueryError(format!("{given}: that place is private")));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .and_then(|f| f.take(4 * max_chars as u64 + 4).read_to_end(&mut bytes))
        .map_err(|e| QueryError(format!("{given}: {e}")))?;
    if bytes.contains(&0) {
        return Err(QueryError(format!("{given}: not a text file")));
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut chars = text.chars();
    let shown: String = chars.by_ref().take(max_chars).collect();
    let more = chars.next().is_some();
    Ok((path, shown, more))
}

/// Whether a path under home, given relative to it, is in a place never searched or read.
pub fn is_private(inside_home: &Path) -> bool {
    NEVER.iter().any(|n| inside_home.starts_with(n))
        || inside_home
            .components()
            .any(|c| NEVER_NAMED.iter().any(|n| c.as_os_str() == *n))
}

/// Whether a directory under home, given relative to it, holds a place never searched or read:
/// home itself, `.config` (which holds browser profiles) and the like.
pub fn holds_private(inside_home: &Path) -> bool {
    NEVER.iter().any(|n| Path::new(n).starts_with(inside_home))
}

/// The user's home directory.
pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// How a file's name is matched.
#[derive(Debug)]
enum Name {
    Any,
    Glob(GlobMatcher),
    Words(Vec<String>),
}

impl Name {
    fn new(name: Option<&str>) -> Result<Name, QueryError> {
        let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else {
            return Ok(Name::Any);
        };
        if name.contains(['*', '?', '[']) {
            let glob = GlobBuilder::new(name)
                .case_insensitive(true)
                .literal_separator(true)
                .build()
                .map_err(|e| QueryError(format!("the name {name:?}: {e}")))?;
            return Ok(Name::Glob(glob.compile_matcher()));
        }
        Ok(Name::Words(
            name.split_whitespace().map(str::to_lowercase).collect(),
        ))
    }

    fn matches(&self, file_name: &str) -> bool {
        match self {
            Name::Any => true,
            Name::Glob(glob) => glob.is_match(file_name),
            Name::Words(words) => {
                let lower = file_name.to_lowercase();
                words.iter().all(|w| lower.contains(w.as_str()))
            }
        }
    }
}

/// Runs `query`.
pub fn search(query: &Query) -> Result<Results, QueryError> {
    let started = Instant::now();
    let deadline = started + query.time_limit;
    let home = home();
    let roots: Vec<PathBuf> = if query.roots.is_empty() {
        home.clone().into_iter().collect()
    } else {
        query.roots.clone()
    };
    let Some((first, rest)) = roots.split_first() else {
        return Err(QueryError("no directory to search, and no home".into()));
    };
    let name = Name::new(query.name.as_deref())?;
    // A folder is found by its name alone: a query for a kind, a size, an age or text is one for
    // files.
    let folders = !matches!(name, Name::Any)
        && query.kinds.is_empty()
        && query.contains.is_none()
        && query.min_size.is_none()
        && query.max_size.is_none()
        && query.modified_since.is_none();
    let kinds = kinds::Selection::new(&query.kinds).map_err(QueryError)?;
    let contains = match query.contains.as_deref().map(str::trim) {
        Some(text) if !text.is_empty() => Some(
            RegexMatcherBuilder::new()
                .case_insensitive(true)
                .fixed_strings(true)
                .build(text)
                .map_err(|e| QueryError(format!("the text {text:?}: {e}")))?,
        ),
        _ => None,
    };
    let never: Vec<PathBuf> = home
        .iter()
        .flat_map(|h| NEVER.iter().map(move |n| h.join(n)))
        .collect();

    let mut walk = WalkBuilder::new(first);
    for root in rest {
        walk.add(root);
    }
    walk.hidden(!query.hidden)
        .follow_links(false)
        // A home directory is no repository: only .gitignore files inside repositories count.
        .require_git(true)
        .filter_entry(move |entry| {
            let named = entry.file_type().is_some_and(|t| t.is_dir())
                && NEVER_NAMED.iter().any(|n| entry.file_name() == *n);
            !named && !never.iter().any(|n| entry.path() == n)
        });

    let collected: Arc<Mutex<(Vec<Found>, usize)>> = Arc::default();
    let complete = Arc::new(Mutex::new(true));
    walk.build_parallel().run(|| {
        let collected = Arc::clone(&collected);
        let complete = Arc::clone(&complete);
        let name = &name;
        let kinds = &kinds;
        let contains = contains.clone();
        let mut searcher = SearcherBuilder::new()
            .binary_detection(BinaryDetection::quit(b'\x00'))
            .line_number(true)
            .build();
        Box::new(move |entry| {
            if Instant::now() >= deadline {
                *complete.lock().expect("not poisoned") = false;
                return WalkState::Quit;
            }
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            let keep = |found: Found| {
                let mut collected = collected.lock().expect("not poisoned");
                if collected.0.len() < MAX_COLLECTED {
                    collected.0.push(found);
                } else {
                    collected.1 += 1;
                }
            };
            if entry.file_type().is_some_and(|t| t.is_dir()) {
                if folders
                    && entry.depth() > 0
                    && name.matches(&entry.file_name().to_string_lossy())
                    && let Some(found) = folder(entry.path())
                {
                    keep(found);
                }
                return WalkState::Continue;
            }
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                return WalkState::Continue;
            }
            let path = entry.path();
            let file_name = entry.file_name().to_string_lossy();
            if !name.matches(&file_name) || !kinds.matches(path) {
                return WalkState::Continue;
            }
            let Ok(metadata) = entry.metadata() else {
                return WalkState::Continue;
            };
            let size = metadata.len();
            let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if query.min_size.is_some_and(|min| size < min)
                || query.max_size.is_some_and(|max| size > max)
                || query.modified_since.is_some_and(|since| modified < since)
            {
                return WalkState::Continue;
            }
            let line = match &contains {
                None => None,
                Some(_) if size > MAX_CONTENT_SIZE => return WalkState::Continue,
                Some(matcher) => match first_match(&mut searcher, matcher, path) {
                    Some(line) => Some(line),
                    None => return WalkState::Continue,
                },
            };
            let found = Found {
                path: path.to_owned(),
                kind: kind_of(path),
                size,
                modified,
                line,
                contents: None,
            };
            keep(found);
            WalkState::Continue
        })
    });

    let (mut found, uncollected) = std::mem::take(&mut *collected.lock().expect("not poisoned"));
    found.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.path.cmp(&b.path))
    });
    let more = found.len().saturating_sub(query.limit) + uncollected;
    found.truncate(query.limit);
    let complete = *complete.lock().expect("not poisoned");
    Ok(Results {
        found,
        more,
        complete,
        took: started.elapsed(),
    })
}

/// A folder as found, with what it holds.
fn folder(path: &Path) -> Option<Found> {
    let modified = std::fs::metadata(path)
        .ok()?
        .modified()
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let mut contents = Contents::default();
    for entry in std::fs::read_dir(path).ok()?.flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            contents.hidden += 1;
        } else if entry.file_type().is_ok_and(|t| t.is_dir()) {
            contents.folders += 1;
        } else {
            contents.files += 1;
        }
    }
    Some(Found {
        path: path.to_owned(),
        kind: Some("folder"),
        size: 0,
        modified,
        line: None,
        contents: Some(contents),
    })
}

/// The first line of `path` that `matcher` matches: its number and text, shortened.
fn first_match(
    searcher: &mut grep_searcher::Searcher,
    matcher: &grep_regex::RegexMatcher,
    path: &Path,
) -> Option<(u64, String)> {
    let mut first = None;
    let _ = searcher.search_path(
        matcher,
        path,
        Lossy(|number, line| {
            let line = line.trim();
            let mut text: String = line.chars().take(MAX_LINE).collect();
            if text.len() < line.len() {
                text.push('…');
            }
            first = Some((number, text));
            Ok(false)
        }),
    );
    first
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// A scratch directory with files, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Scratch {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "skyarch-files-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }

        fn file(&self, path: &str, text: &str, age: Duration) -> PathBuf {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
            path
        }

        fn query(&self) -> Query {
            Query {
                roots: vec![self.0.clone()],
                ..Query::default()
            }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const DAY: Duration = Duration::from_secs(86_400);

    fn names(results: &Results) -> Vec<String> {
        results
            .found
            .iter()
            .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_name_finds_a_folder_with_what_it_holds() {
        let s = Scratch::new();
        s.file("Documents/bird-list/heron.txt", "x", DAY);
        s.file("Documents/bird-list/robin.txt", "x", DAY);
        s.file("Documents/bird-list/.order", "x", DAY);
        s.file("Documents/bird-list/owls/barn.txt", "x", DAY);
        let r = search(&Query {
            name: Some("bird-list".into()),
            ..s.query()
        })
        .unwrap();
        assert_eq!(names(&r), ["bird-list"]);
        assert_eq!(r.found[0].kind, Some("folder"));
        assert_eq!(
            r.found[0].contents,
            Some(Contents {
                files: 2,
                folders: 1,
                hidden: 1
            })
        );
        // A query for a kind of file finds no folder.
        let r = search(&Query {
            name: Some("bird-list".into()),
            kinds: vec!["pdf".into()],
            ..s.query()
        })
        .unwrap();
        assert!(r.found.is_empty());
    }

    #[test]
    fn finds_by_name_newest_first_with_size_and_age() {
        let s = Scratch::new();
        s.file("Documents/Invoice March.pdf", "x", 30 * DAY);
        s.file("Downloads/invoice-april.pdf", "xyz", DAY);
        s.file("Downloads/holiday.jpg", "x", DAY);
        s.file(".hidden/invoice-secret.pdf", "x", DAY);
        let r = search(&Query {
            name: Some("invoice".into()),
            ..s.query()
        })
        .unwrap();
        assert_eq!(names(&r), ["invoice-april.pdf", "Invoice March.pdf"]);
        assert_eq!(r.found[0].size, 3);
        assert_eq!(r.found[0].kind, Some("pdf"));
        assert!(r.complete);
        let r = search(&Query {
            name: Some("*.PDF".into()),
            hidden: true,
            ..s.query()
        })
        .unwrap();
        assert_eq!(r.found.len(), 3);
    }

    #[test]
    fn filters_by_kind_age_size_and_limit() {
        let s = Scratch::new();
        s.file("a.png", "x", 10 * DAY);
        s.file("b.jpg", "xxxxxxxxxx", DAY);
        s.file("c.txt", "x", DAY);
        s.file("d.rs", "fn main() {}", DAY);
        let images = Query {
            kinds: vec!["image".into()],
            ..s.query()
        };
        assert_eq!(names(&search(&images).unwrap()), ["b.jpg", "a.png"]);
        let recent = Query {
            modified_since: Some(SystemTime::now() - 2 * DAY),
            ..images.clone()
        };
        assert_eq!(names(&search(&recent).unwrap()), ["b.jpg"]);
        let small = Query {
            max_size: Some(5),
            ..images.clone()
        };
        assert_eq!(names(&search(&small).unwrap()), ["a.png"]);
        let rust = Query {
            kinds: vec!["rust".into()],
            ..s.query()
        };
        assert_eq!(names(&search(&rust).unwrap()), ["d.rs"]);
        let one = Query { limit: 1, ..images };
        let r = search(&one).unwrap();
        assert_eq!((r.found.len(), r.more), (1, 1));
        let unknown = Query {
            kinds: vec!["spaceship".into()],
            ..s.query()
        };
        assert!(search(&unknown).is_err());
    }

    #[test]
    fn reads_text_files_at_home_but_not_private_ones() {
        let s = Scratch::new();
        s.file("notes.md", "first line\nsecond line\n", DAY);
        s.file(
            ".ssh/id_ed25519",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            DAY,
        );
        s.file("p/node_modules/x/readme.md", "x", DAY);
        fs::write(s.0.join("photo.jpg"), b"\xff\xd8\x00\x10").unwrap();
        let (_, text, more) = read_text_in(&s.0, "~/notes.md", 100).unwrap();
        assert_eq!((text.as_str(), more), ("first line\nsecond line\n", false));
        let (_, text, more) = read_text_in(&s.0, "~/notes.md", 5).unwrap();
        assert_eq!((text.as_str(), more), ("first", true));
        let refused = |path: &str| read_text_in(&s.0, path, 100).unwrap_err().0;
        assert!(refused("~/.ssh/id_ed25519").contains("private"));
        assert!(refused("~/.ssh/no-such-file").contains("private"));
        for agent in ["claude-code/config/.claude.json", "codex/config/auth.json"] {
            let inside = format!(".local/share/skyarch/{agent}");
            s.file(&inside, "{}", DAY);
            assert!(refused(&format!("~/{inside}")).contains("private"));
        }
        assert!(refused("~/p/node_modules/x/readme.md").contains("private"));
        assert!(refused("~/photo.jpg").contains("not a text file"));
        assert!(refused("~/../../etc/passwd").contains("home directory"));
        assert!(refused("/etc/hostname").contains("home directory"));
    }

    #[test]
    fn finds_by_content_with_the_line() {
        let s = Scratch::new();
        s.file(
            "notes/meeting.md",
            "# Monday\nAgenda: the Budget for 2027\n",
            DAY,
        );
        s.file("notes/other.md", "nothing here\n", DAY);
        fs::write(s.0.join("notes/binary.bin"), b"budget\x00\x01").unwrap();
        let r = search(&Query {
            contains: Some("budget".into()),
            ..s.query()
        })
        .unwrap();
        assert_eq!(names(&r), ["meeting.md"]);
        assert_eq!(
            r.found[0].line,
            Some((2, "Agenda: the Budget for 2027".into()))
        );
    }
}
