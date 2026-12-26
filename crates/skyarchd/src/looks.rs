//! Whether a command of the agent's surely only looks: what "Allow for this request" covers.
//!
//! The question is asked the safe way round. There is a list of programs with the options of each that only
//! read and print, and a small grammar of the shell with nothing in it that the shell would expand. A command is
//! covered when all of it is that, and reads only in the folder it was allowed for, in `/usr` and in `/etc`, and
//! nothing that may hold a key, a password or a sign-in. Anything else, known to be harmful or just not
//! known, asks. So a word this module hasn't heard of is a question to the person and never a yes.
//!
//! What runs is not the agent's text but what was understood of it, written anew: each word in quotes, each
//! program by its whole path ([`Looks::script`]). The shell can't read something else in it. And the kernel
//! holds it to looking (`skyarch terminal`): it can write nothing, reach no network and no other program, and
//! read no other folder, so that a program that does more than its list says still can't.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// The most files looked at for one that keeps a secret, before a command that reads a whole folder, and how
/// long that may take. A folder with more is asked about.
const MOST_FILES: usize = 200_000;
const LOOKED_WITHIN: Duration = Duration::from_millis(1500);

/// A command that surely only looks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Looks {
    /// What bash gets: the same command with nothing left to expand.
    pub script: String,
    /// Whether it asks what the system says of itself.
    pub system: bool,
    /// The programs it runs, for the audit log: names of the list, none of the person's words.
    pub programs: Vec<&'static str>,
}

/// Whether `command`, run in `folder`, surely only looks; else why that isn't sure, for the person.
/// Both folders are real ones (without links).
pub fn only_looks(command: &str, folder: &Path, home: &Path) -> Result<Looks, String> {
    let place = Place::of(folder, home)?;
    let parsed = parse(command)?;
    let mut looks = Looks {
        script: String::new(),
        system: false,
        programs: Vec::new(),
    };
    for part in &parsed {
        looks.script += part.before;
        let read = judge(&part.words, &place, part.before == PIPE)?;
        if !Path::new("/usr/bin")
            .join(read.program)
            .metadata()
            .is_ok_and(|m| m.is_file() && m.uid() == 0)
        {
            return Err(format!("{} isn't installed", read.program));
        }
        looks.script += &quoted(&format!("/usr/bin/{}", read.program));
        for word in &part.words[1..] {
            looks.script += " ";
            looks.script += &quoted(word);
        }
        looks.script += &part.redirects;
        looks.system |= read.system;
        if !looks.programs.contains(&read.program) {
            looks.programs.push(read.program);
        }
    }
    Ok(looks)
}

/// `word` as the shell takes it for just that.
fn quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

// The shell's grammar, as much of it as is taken.

const PIPE: &str = " | ";

/// One program with its words.
#[derive(Debug, Default, PartialEq)]
struct Part {
    /// What stands between it and the one before.
    before: &'static str,
    words: Vec<String>,
    /// Where its output goes, of the few ways that write to nothing.
    redirects: String,
}

/// The parts of `command`, or what in it isn't taken.
fn parse(command: &str) -> Result<Vec<Part>, String> {
    let chars: Vec<char> = command.trim().chars().collect();
    let mut parts = Vec::new();
    let mut part = Part::default();
    // The word so far; none between words.
    let mut word: Option<String> = None;
    let mut at = 0;
    let next = |at: usize| chars.get(at).copied();
    let ends = |c: Option<char>| c.is_none_or(|c| " \t\n;|&".contains(c));
    while let Some(c) = next(at) {
        at += 1;
        match c {
            ' ' | '\t' => part.words.extend(word.take()),
            '\'' => {
                let end = chars[at..].iter().position(|c| *c == '\'');
                let end = at + end.ok_or("a quote in it has no end")?;
                word.get_or_insert_default().extend(&chars[at..end]);
                at = end + 1;
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    let c = next(at).ok_or("a quote in it has no end")?;
                    at += 1;
                    match c {
                        '"' => break,
                        '$' | '`' => return Err(EXPANDS.into()),
                        '\\' => match next(at) {
                            Some(c @ ('"' | '\\' | '$' | '`')) => {
                                word.push(c);
                                at += 1;
                            }
                            Some('\n') | None => return Err(UNUSUAL.into()),
                            // The shell leaves it as it is.
                            Some(_) => word.push('\\'),
                        },
                        c => word.push(c),
                    }
                }
            }
            '>' => {
                // `>/dev/null`, `2>/dev/null` and `2>&1`, and no other.
                let from = match word.as_deref() {
                    None => "",
                    Some("1") if chars[at - 2] == '1' => "1",
                    Some("2") if chars[at - 2] == '2' => "2",
                    Some(_) => return Err(WRITES.into()),
                };
                word = None;
                let rest: String = chars[at..].iter().take(11).collect();
                let to = [" /dev/null", "/dev/null", "&1", "&2"];
                let to = to
                    .into_iter()
                    .find(|to| rest.starts_with(to))
                    .ok_or(WRITES)?;
                at += to.chars().count();
                if !ends(next(at)) {
                    return Err(WRITES.into());
                }
                part.redirects += &format!(" {from}>{}", to.trim_start());
            }
            '|' | '&' | ';' | '\n' => {
                let double = next(at) == Some(c);
                let before = match (c, double) {
                    ('|', false) if next(at) != Some('&') => PIPE,
                    ('|', true) => " || ",
                    ('&', true) => " && ",
                    ('&', false) => return Err("it leaves something running".into()),
                    (';' | '\n', false) => "; ",
                    _ => return Err(UNUSUAL.into()),
                };
                at += usize::from(double);
                part.words.extend(word.take());
                if part.words.is_empty() {
                    return Err(UNUSUAL.into());
                }
                parts.push(std::mem::take(&mut part));
                part.before = before;
            }
            '$' | '`' | '*' | '?' | '[' | ']' | '{' | '}' | '~' => return Err(EXPANDS.into()),
            '<' => return Err("it takes its input from somewhere else".into()),
            c if c.is_alphanumeric() || "_./:=@,+%-^!".contains(c) => {
                word.get_or_insert_default().push(c);
            }
            _ => return Err(UNUSUAL.into()),
        }
    }
    part.words.extend(word);
    if part.words.is_empty() {
        // Nothing, or a `;` at the end.
        if part.before != "; " || !part.redirects.is_empty() {
            return Err(UNUSUAL.into());
        }
    } else {
        parts.push(part);
    }
    // Nobody who reads the card or the log is to be shown something else.
    let hidden = |c: char| c.is_control() && c != '\t';
    match parts
        .iter()
        .flat_map(|p| &p.words)
        .any(|w| w.contains(hidden))
    {
        true => Err(UNUSUAL.into()),
        false => Ok(parts),
    }
}

const EXPANDS: &str = "the shell would put something else in place of a part of it";
const WRITES: &str = "it writes to a file";
const UNUSUAL: &str = "it has a part that skyarch doesn't read";

// Where it may look.

/// The folder a command runs in, and what may be read from there.
#[derive(Debug)]
struct Place<'a> {
    folder: &'a Path,
    /// Whether files may be read too, and not only their names: not in the home itself or above it, where that
    /// would be everything.
    contents: bool,
}

/// Whether files in `folder` may be read by what [`only_looks`], and not only listed.
pub fn reads_files(folder: &Path, home: &Path) -> bool {
    Place::of(folder, home).is_ok_and(|place| place.contents)
}

impl<'a> Place<'a> {
    fn of(folder: &'a Path, home: &Path) -> Result<Place<'a>, String> {
        let system = [Path::new("/usr"), Path::new("/etc")];
        let below = folder
            .strip_prefix(home)
            .ok()
            .filter(|rest| *rest != Path::new(""));
        if let Some(below) = below {
            // Programs keep their settings and sign-ins in hidden folders there.
            let hidden = |c: Component<'_>| c.as_os_str().as_encoded_bytes().starts_with(b".");
            if below.components().any(hidden) || keeps_secret(below) {
                return Err("its folder may hold keys, passwords or sign-ins".into());
            }
        }
        Ok(Place {
            folder,
            contents: below.is_some() || system.iter().any(|s| folder.starts_with(s)),
        })
    }

    /// The real path of `word`, if it is there and may be looked at.
    fn path(&self, word: &str) -> Result<PathBuf, String> {
        let path = fs::canonicalize(self.folder.join(word))
            .map_err(|_| format!("{} can't be found", shown(word)))?;
        let within = |base: &Path| path.strip_prefix(base).ok().map(Path::to_owned);
        if let Some(below) = within(Path::new("/usr")) {
            return match below.starts_with("local") && keeps_secret(&below) {
                true => Err(secret(word)),
                false => Ok(path),
            };
        }
        let below = within(self.folder)
            .or_else(|| within(Path::new("/etc")))
            .ok_or_else(|| format!("{} is outside its folder", shown(word)))?;
        if keeps_secret(&below) {
            return Err(secret(word));
        }
        Ok(path)
    }

    /// [`Place::path`] of something whose contents are read.
    fn content(&self, word: &str) -> Result<PathBuf, String> {
        let path = self.path(word)?;
        let system = path.starts_with("/usr") || path.starts_with("/etc");
        if !self.contents && !system {
            return Err(
                "it reads files, and in this folder that would be too much to allow at once".into(),
            );
        }
        Ok(path)
    }
}

fn shown(word: &str) -> String {
    let short: String = word.chars().take(60).collect();
    format!(
        "“{short}{}”",
        if short.len() < word.len() { "…" } else { "" }
    )
}

fn secret(word: &str) -> String {
    format!("{} may hold a key, a password or a sign-in", shown(word))
}

/// Whether a part of `path` has a name that things have which let somebody in.
fn keeps_secret(path: &Path) -> bool {
    path.components().any(|c| match c {
        Component::Normal(name) => is_secret(name),
        _ => false,
    })
}

/// Whether what has this name may hold a key, a password or a sign-in.
fn is_secret(name: &OsStr) -> bool {
    /// Folders and files known for it.
    const NAMES: [&str; 34] = [
        ".ssh",
        ".gnupg",
        ".aws",
        ".azure",
        ".kube",
        ".docker",
        ".password-store",
        ".mozilla",
        ".thunderbird",
        ".config",
        ".local",
        ".claude",
        ".codex",
        ".gemini",
        ".netrc",
        "_netrc",
        ".npmrc",
        ".yarnrc",
        ".yarnrc.yml",
        ".pypirc",
        ".pgpass",
        ".my.cnf",
        ".git-credentials",
        ".gitconfig",
        ".htpasswd",
        ".envrc",
        ".direnv",
        ".vault-token",
        ".terraform.d",
        ".bash_history",
        ".zsh_history",
        "shadow",
        "gshadow",
        "auth.json",
    ];
    const ENDS: [&str; 20] = [
        ".pem",
        ".key",
        ".p12",
        ".pfx",
        ".p8",
        ".kdbx",
        ".kdb",
        ".jks",
        ".keystore",
        ".gpg",
        ".pgp",
        ".asc",
        ".ppk",
        ".ovpn",
        ".age",
        ".tfstate",
        ".tfvars",
        ".env",
        ".keytab",
        ".mobileconfig",
    ];
    const PARTS: [&str; 14] = [
        "secret",
        "credential",
        "passwd",
        "password",
        "token",
        "apikey",
        "api_key",
        "api-key",
        "private",
        "keyring",
        "wallet",
        "cookie",
        "service-account",
        "service_account",
    ];
    /// What people write programs and pages in: `token.rs` is about tokens and holds none.
    const SOURCES: [&str; 26] = [
        ".rs", ".py", ".js", ".mjs", ".ts", ".tsx", ".jsx", ".go", ".c", ".h", ".cc", ".cpp",
        ".hpp", ".java", ".kt", ".swift", ".rb", ".php", ".cs", ".lua", ".css", ".scss", ".html",
        ".md", ".rst", ".svg",
    ];
    let name = name.to_string_lossy().to_lowercase();
    let ends = |ends: &[&str]| ends.iter().any(|end| name.ends_with(end));
    NAMES.contains(&name.as_str())
        || name.starts_with(".env")
        || name.starts_with("id_")
        || name == "env"
        || ends(&ENDS)
        || (!ends(&SOURCES) && PARTS.iter().any(|part| name.contains(part)))
}

/// Whether anything in `folder` may hold a secret: all of it is read. `skips` are folders left out by name, and
/// `hidden` says whether hidden ones are read. Links aren't followed, as those who read it don't either.
fn holds_secret(folder: &Path, skips: &[&str], hidden: bool) -> Result<(), String> {
    let until = Instant::now() + LOOKED_WITHIN;
    let mut folders = vec![folder.to_owned()];
    let mut count = 0;
    while let Some(folder) = folders.pop() {
        let entries = fs::read_dir(&folder).map_err(|_| "a folder in it can't be read")?;
        for entry in entries {
            let entry = entry.map_err(|_| "a folder in it can't be read")?;
            count += 1;
            if count > MOST_FILES || Instant::now() > until {
                return Err("it reads a folder with too much in it to look through first".into());
            }
            let name = entry.file_name();
            if !hidden && name.as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let is_folder = entry.file_type().is_ok_and(|t| t.is_dir());
            if is_folder && skips.iter().any(|skip| name == *skip) {
                continue;
            }
            // Addresses in it may have a password.
            let git = folder.file_name() == Some(OsStr::new(".git")) && name == "config";
            if git || is_secret(&name) {
                let word = entry
                    .path()
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned());
                let word = if git {
                    ".git/config".into()
                } else {
                    word.unwrap_or_default()
                };
                return Err(format!("it reads everything there, and {}", secret(&word)));
            }
            if is_folder {
                folders.push(entry.path());
            }
        }
    }
    Ok(())
}

// The programs.

/// What a program that was judged needs.
struct Read {
    program: &'static str,
    system: bool,
}

/// What the words of a program are that are no options.
#[derive(Clone, Copy, PartialEq)]
enum Words {
    /// It takes none.
    None,
    /// Words that name nothing on the disk.
    Text,
    /// Files and folders whose names, sizes and dates it tells.
    Names,
    /// Files whose contents it prints, or something of them. Without one it reads its input.
    Files,
    /// The same, at most one: the second is written.
    File,
    /// A pattern, and then files.
    Pattern,
    /// A filter of jq's, and then files. A filter can read files itself ([`filter_reads`]).
    Jq,
    /// Words that only change its input.
    Filter,
}

struct Program {
    name: &'static str,
    /// Its options of one letter: those alone, and those with a value.
    flags: &'static str,
    valued: &'static str,
    /// Its long ones, likewise; a value is given with `=`.
    long: &'static [&'static str],
    long_valued: &'static [&'static str],
    words: Words,
    /// Whether a number is an option (`head -20`).
    number: bool,
    system: bool,
}

const fn program(
    name: &'static str,
    flags: &'static str,
    valued: &'static str,
    long: &'static [&'static str],
    long_valued: &'static [&'static str],
    words: Words,
) -> Program {
    Program {
        name,
        flags,
        valued,
        long,
        long_valued,
        words,
        number: false,
        system: false,
    }
}

const fn system(program: Program) -> Program {
    Program {
        system: true,
        ..program
    }
}

const fn numbered(program: Program) -> Program {
    Program {
        number: true,
        ..program
    }
}

/// The programs that need no more than their options told. An option that isn't here asks: among those are all
/// that write (`sort -o`), run something (`rg --pre`), follow links, wait for more (`tail -f`) or take their
/// files from a list.
const PROGRAMS: &[Program] = &[
    program(
        "ls",
        "aAbBcCdFghHiklLmnNopqQrRsStuvxX1",
        "Iw",
        &[
            "all",
            "almost-all",
            "human-readable",
            "recursive",
            "reverse",
            "directory",
            "size",
            "si",
            "inode",
            "full-time",
            "group-directories-first",
            "no-group",
            "numeric-uid-gid",
        ],
        &[
            "sort",
            "time",
            "color",
            "format",
            "time-style",
            "block-size",
            "ignore",
            "hide",
        ],
        Words::Names,
    ),
    program(
        "tree",
        "adfipsughDFrtvUcnNqQxJ",
        "LPI",
        &["dirsfirst", "noreport", "du", "si", "prune", "gitignore"],
        &[],
        Words::Names,
    ),
    program(
        "stat",
        "Lft",
        "c",
        &["file-system", "terse", "dereference"],
        &["format", "printf"],
        Words::Names,
    ),
    program(
        "du",
        "abcDhHklmsSx0",
        "dBt",
        &[
            "all",
            "apparent-size",
            "bytes",
            "total",
            "human-readable",
            "si",
            "summarize",
            "one-file-system",
        ],
        &["max-depth", "block-size", "threshold", "time", "exclude"],
        Words::Names,
    ),
    program("realpath", "emPsz", "", &[], &[], Words::Names),
    program("readlink", "femnsz", "", &[], &[], Words::Names),
    program("pwd", "LP", "", &[], &[], Words::None),
    program("basename", "az", "s", &[], &["suffix"], Words::Text),
    program("dirname", "z", "", &[], &[], Words::Text),
    program("echo", "neE", "", &[], &[], Words::Text),
    program("true", "", "", &[], &[], Words::None),
    program("which", "a", "", &[], &[], Words::Text),
    program(
        "cat",
        "AbeEnstTuv",
        "",
        &["number", "show-all", "number-nonblank", "squeeze-blank"],
        &[],
        Words::Files,
    ),
    numbered(program(
        "head",
        "qvz",
        "nc",
        &["quiet", "verbose"],
        &["lines", "bytes"],
        Words::Files,
    )),
    numbered(program(
        "tail",
        "qvz",
        "nc",
        &["quiet", "verbose"],
        &["lines", "bytes"],
        Words::Files,
    )),
    program(
        "wc",
        "clLmw",
        "",
        &["lines", "words", "bytes", "chars", "max-line-length"],
        &[],
        Words::Files,
    ),
    program("nl", "p", "abfhinsvw", &[], &[], Words::Files),
    program(
        "file",
        "bhiLkNr",
        "",
        &["brief", "mime", "mime-type", "mime-encoding"],
        &[],
        Words::Files,
    ),
    program(
        "cut",
        "sz",
        "bcdf",
        &["complement", "only-delimited"],
        &[
            "bytes",
            "characters",
            "delimiter",
            "fields",
            "output-delimiter",
        ],
        Words::Files,
    ),
    program(
        "sort",
        "bdfghiMnRrVucsz",
        "kt",
        &[
            "numeric-sort",
            "reverse",
            "unique",
            "human-numeric-sort",
            "version-sort",
            "ignore-case",
        ],
        &["key", "field-separator"],
        Words::Files,
    ),
    program(
        "uniq",
        "cdDuiz",
        "fsw",
        &["count", "repeated", "unique", "ignore-case"],
        &[],
        Words::File,
    ),
    program(
        "tr",
        "cCdst",
        "",
        &["delete", "squeeze-repeats", "complement"],
        &[],
        Words::Filter,
    ),
    program("cmp", "bls", "", &["silent", "quiet"], &[], Words::Files),
    program(
        "diff",
        "uqbBwaNiEtsyp",
        "U",
        &[
            "unified",
            "brief",
            "side-by-side",
            "ignore-all-space",
            "ignore-space-change",
            "ignore-blank-lines",
        ],
        &["unified", "color", "width"],
        Words::Files,
    ),
    program("md5sum", "bt", "", &[], &[], Words::Files),
    program("sha1sum", "bt", "", &[], &[], Words::Files),
    program("sha256sum", "bt", "", &[], &[], Words::Files),
    program("sha512sum", "bt", "", &[], &[], Words::Files),
    program("b2sum", "bt", "", &[], &[], Words::Files),
    program(
        "jq",
        "rcsSCMej",
        "",
        &[
            "raw-output",
            "compact-output",
            "slurp",
            "sort-keys",
            "exit-status",
        ],
        &[],
        Words::Jq,
    ),
    program(
        "grep",
        "EFGPivwxcLlqsohHnTUzaryb",
        "emABC",
        &[
            "recursive",
            "ignore-case",
            "line-number",
            "files-with-matches",
            "files-without-match",
            "count",
            "invert-match",
            "word-regexp",
            "line-regexp",
            "extended-regexp",
            "fixed-strings",
            "perl-regexp",
            "no-messages",
            "only-matching",
            "with-filename",
            "no-filename",
            "quiet",
            "text",
            "color",
        ],
        &[
            "include",
            "exclude",
            "exclude-dir",
            "color",
            "colour",
            "context",
            "after-context",
            "before-context",
            "max-count",
            "regexp",
            "binary-files",
        ],
        Words::Pattern,
    ),
    program(
        "rg",
        "iSsFwxvclnNHIopqUaP",
        "eABCmgtTjMr",
        &[
            "ignore-case",
            "smart-case",
            "case-sensitive",
            "fixed-strings",
            "word-regexp",
            "line-regexp",
            "line-number",
            "no-line-number",
            "files",
            "files-with-matches",
            "files-without-match",
            "count",
            "count-matches",
            "only-matching",
            "no-heading",
            "heading",
            "json",
            "stats",
            "multiline",
            "pcre2",
            "no-messages",
            "trim",
            "column",
            "vimgrep",
            "invert-match",
            "with-filename",
            "no-filename",
            "quiet",
            "text",
        ],
        &[
            "glob",
            "iglob",
            "type",
            "type-not",
            "after-context",
            "before-context",
            "context",
            "max-count",
            "max-depth",
            "max-filesize",
            "max-columns",
            "sort",
            "sortr",
            "color",
            "regexp",
            "replace",
        ],
        Words::Pattern,
    ),
    system(program(
        "df",
        "ahHiklPT",
        "Btx",
        &[
            "all",
            "human-readable",
            "si",
            "inodes",
            "local",
            "print-type",
            "total",
            "output",
        ],
        &["output", "type", "exclude-type", "block-size"],
        Words::Names,
    )),
    system(program(
        "free",
        "bkmghtwl",
        "",
        &[
            "bytes", "kibi", "mebi", "gibi", "human", "si", "total", "wide",
        ],
        &[],
        Words::None,
    )),
    system(program(
        "uptime",
        "ps",
        "",
        &["pretty", "since"],
        &[],
        Words::None,
    )),
    system(program(
        "uname",
        "asnrvmpio",
        "",
        &["all"],
        &[],
        Words::None,
    )),
    system(program("arch", "", "", &[], &[], Words::None)),
    system(program("nproc", "", "", &["all"], &["ignore"], Words::None)),
    system(program(
        "lscpu",
        "aeyJp",
        "",
        &["all", "json", "extended"],
        &[],
        Words::None,
    )),
    system(program(
        "lsblk",
        "abfilmnprStJT",
        "o",
        &["all", "bytes", "fs", "json", "list", "paths", "topology"],
        &["output"],
        Words::None,
    )),
    program(
        "id",
        "ugGnr",
        "",
        &["user", "group", "groups", "name", "real"],
        &[],
        Words::Text,
    ),
    program("whoami", "", "", &[], &[], Words::None),
];

/// The options and the other words of a program.
#[derive(Default)]
struct Given<'a> {
    /// Each option as it is known, a letter or a long name, with its value.
    options: Vec<(&'a str, Option<&'a str>)>,
    words: Vec<&'a str>,
}

impl<'a> Given<'a> {
    fn has(&self, names: &[&str]) -> bool {
        self.options.iter().any(|(name, _)| names.contains(name))
    }

    fn values(&self, names: &[&str]) -> Vec<&'a str> {
        let of = self.options.iter().filter(|(name, _)| names.contains(name));
        of.filter_map(|(_, value)| *value).collect()
    }

    /// Reads `words` as `program` does.
    fn read(program: &Program, words: &'a [String]) -> Result<Given<'a>, String> {
        let mut given = Given::default();
        let mut words = words.iter().map(String::as_str);
        let unknown = |option: &str| {
            Err(format!(
                "{} {} may do more than look",
                program.name,
                shown(option)
            ))
        };
        while let Some(word) = words.next() {
            if word == "--" {
                given.words.extend(words.by_ref());
            } else if let Some(long) = word.strip_prefix("--") {
                let (name, value) = match long.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (long, None),
                };
                let known = if value.is_some() {
                    program.long_valued
                } else {
                    program.long
                };
                if !known.contains(&name) {
                    return unknown(word);
                }
                given.options.push((name, value));
            } else if let Some(letters) = word.strip_prefix('-').filter(|l| !l.is_empty()) {
                if program.number && letters.bytes().all(|b| b.is_ascii_digit()) {
                    continue;
                }
                for (at, letter) in letters.char_indices() {
                    let after = &letters[at + letter.len_utf8()..];
                    let option = &letters[at..at + letter.len_utf8()];
                    if program.valued.contains(letter) {
                        let value = match after {
                            "" => words.next().ok_or("an option in it has no value")?,
                            value => value,
                        };
                        given.options.push((option, Some(value)));
                        break;
                    }
                    if !program.flags.contains(letter) {
                        return unknown(word);
                    }
                    given.options.push((option, None));
                }
            } else {
                given.words.push(word);
            }
        }
        Ok(given)
    }
}

const WAITS: &str = "it would wait for something to be typed";

/// Judges one program with its words; `piped` says that it gets another's output.
fn judge(words: &[String], place: &Place<'_>, piped: bool) -> Result<Read, String> {
    let (name, words) = words.split_first().ok_or(UNUSUAL)?;
    match name.as_str() {
        "find" => return find(words, place),
        "sed" => return sed(words, place, piped),
        "git" => return git(words, place),
        "ps" => return ps(words),
        "date" => return date(words),
        "pacman" => return pacman(words),
        _ => {}
    }
    let program = PROGRAMS.iter().find(|p| p.name == name);
    let program =
        program.ok_or_else(|| format!("skyarch doesn't know {} to only look", shown(name)))?;
    let given = Given::read(program, words)?;
    let mut files = given.words.as_slice();
    match program.words {
        Words::None if !files.is_empty() => {
            return Err(format!(
                "{} {} may do more than look",
                program.name,
                shown(files[0])
            ));
        }
        Words::None | Words::Text => {}
        Words::Names => {
            for file in files {
                place.path(file)?;
            }
        }
        Words::Filter => {
            if !piped {
                return Err(WAITS.into());
            }
        }
        Words::Jq => {
            let (filter, files) = files.split_first().ok_or(WAITS)?;
            if filter_reads(filter) {
                return Err("its filter may read other files than those it names".into());
            }
            read_files(program, &given, files, place, piped)?;
        }
        Words::Pattern | Words::Files | Words::File => {
            if program.words == Words::Pattern && !given.has(&["e", "regexp", "files"]) {
                files = files.split_first().ok_or(WAITS)?.1;
            }
            if program.words == Words::File && files.len() > 1 {
                return Err(WRITES.into());
            }
            read_files(program, &given, files, place, piped)?;
        }
    }
    Ok(Read {
        program: program.name,
        system: program.system,
    })
}

/// Whether a filter of jq's may read files by itself: by `import`, `include` and `modulemeta`, which only a field's
/// name (`.include`) may be here. That one of them stands in a text or is a key says nothing and asks, too.
fn filter_reads(filter: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let mut before = "";
    let mut rest = filter;
    while let Some(start) = rest.find(part) {
        let (between, from) = rest.split_at(start);
        let word = &from[..from.find(|c| !part(c)).unwrap_or(from.len())];
        before = if between.is_empty() { before } else { between };
        let field = before.ends_with('.') && !before.ends_with("..");
        if ["import", "include", "modulemeta"].contains(&word) && !field {
            return true;
        }
        rest = &from[word.len()..];
    }
    false
}

/// Whether `files` may be read by `program`, and what it reads without any.
fn read_files(
    program: &Program,
    given: &Given<'_>,
    files: &[&str],
    place: &Place<'_>,
    piped: bool,
) -> Result<(), String> {
    let rg = program.name == "rg";
    let whole = rg || (program.name == "grep" && given.has(&["r", "recursive"]));
    if files.is_empty() && !whole {
        return if piped { Ok(()) } else { Err(WAITS.into()) };
    }
    // Given another's output, rg reads that.
    if files.is_empty() && rg && piped && !given.has(&["files"]) {
        return Ok(());
    }
    let skips = given.values(&["exclude-dir"]);
    // A pattern for files brings back what rg leaves out by itself.
    let hidden = !rg || given.has(&["g", "glob", "iglob", "t", "type", "T", "type-not"]);
    for file in if files.is_empty() { &["."] } else { files } {
        if *file == "-" {
            if !piped {
                return Err(WAITS.into());
            }
            continue;
        }
        let path = place.content(file)?;
        if !path.is_dir() {
            if !path.is_file() {
                return Err(format!("{} is no ordinary file", shown(file)));
            }
        } else if whole {
            if !path.starts_with("/usr") {
                holds_secret(&path, &skips, hidden)?;
            }
        } else if program.name == "diff" {
            // It compares what is in them, and follows links there.
            holds_secret(&path, &[], true)?;
        }
    }
    Ok(())
}

/// `find`, which can delete, write and run things: only tests, and printing names.
fn find(words: &[String], place: &Place<'_>) -> Result<Read, String> {
    const ALONE: [&str; 20] = [
        "-print",
        "-print0",
        "-empty",
        "-a",
        "-and",
        "-o",
        "-or",
        "-not",
        "!",
        "(",
        ")",
        "-xdev",
        "-mount",
        "-prune",
        "-true",
        "-false",
        "-ls",
        "-executable",
        "-daystart",
        "-depth",
    ];
    const VALUED: [&str; 27] = [
        "-name",
        "-iname",
        "-path",
        "-ipath",
        "-wholename",
        "-regex",
        "-iregex",
        "-regextype",
        "-type",
        "-xtype",
        "-size",
        "-mtime",
        "-mmin",
        "-atime",
        "-amin",
        "-ctime",
        "-cmin",
        "-maxdepth",
        "-mindepth",
        "-perm",
        "-user",
        "-group",
        "-links",
        "-printf",
        "-lname",
        "-ilname",
        "-fstype",
    ];
    let mut words = words.iter().map(String::as_str).peekable();
    while let Some(path) = words.next_if(|w| !w.starts_with('-') && !"!()".contains(w)) {
        place.path(path)?;
    }
    while let Some(word) = words.next() {
        if VALUED.contains(&word) {
            words.next().ok_or("an option in it has no value")?;
        } else if word == "-newer" {
            place.path(words.next().ok_or("an option in it has no value")?)?;
        } else if !ALONE.contains(&word) {
            return Err(format!("find {} may do more than look", shown(word)));
        }
    }
    Ok(Read {
        program: "find",
        system: false,
    })
}

/// `sed -n '10,20p' file`, and nothing else of what it can do, which is to write files and run commands.
fn sed(words: &[String], place: &Place<'_>, piped: bool) -> Result<Read, String> {
    let other = "sed can change files and run commands, and this may";
    let [option, script, files @ ..] = words else {
        return Err(other.into());
    };
    let line =
        |line: &str| line == "$" || (!line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()));
    let prints = |part: &str| {
        part.trim()
            .strip_suffix('p')
            .is_some_and(|lines| match lines.split_once(',') {
                Some((from, to)) => line(from) && line(to.strip_prefix('+').unwrap_or(to)),
                None => line(lines),
            })
    };
    if option != "-n" || !script.split(';').all(prints) {
        return Err(other.into());
    }
    if files.is_empty() && !piped {
        return Err(WAITS.into());
    }
    for file in files {
        if file.starts_with('-') || !place.content(file)?.is_file() {
            return Err(other.into());
        }
    }
    Ok(Read {
        program: "sed",
        system: false,
    })
}

/// The questions of git's that tell which files changed and who did what. Not what is in them: a history may
/// hold a key that somebody took out again.
fn git(words: &[String], place: &Place<'_>) -> Result<Read, String> {
    const LISTS: [&str; 6] = [
        "--stat",
        "--shortstat",
        "--numstat",
        "--name-only",
        "--name-status",
        "--summary",
    ];
    const LOG: [&str; 17] = [
        "--oneline",
        "--graph",
        "--decorate",
        "--all",
        "--no-merges",
        "--merges",
        "--reverse",
        "--branches",
        "--tags",
        "--no-color",
        "--abbrev-commit",
        "--first-parent",
        "--no-decorate",
        "--left-right",
        "--no-patch",
        "-s",
        "-i",
    ];
    const LOG_VALUED: [&str; 11] = [
        "--date=",
        "--since=",
        "--until=",
        "--after=",
        "--before=",
        "--author=",
        "--grep=",
        "--format=",
        "--pretty=",
        "--max-count=",
        "--color=",
    ];
    let more = |word: &str| format!("git {} may do more than look", shown(word));
    let (command, words) = words.split_first().ok_or_else(|| more(""))?;
    let number = |w: &str| {
        w.strip_prefix('-')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    // A commit, a branch or a path: none is an option.
    let named = |w: &str| !w.starts_with('-') && !w.contains(':');
    let any = |known: &[&str], w: &str| known.contains(&w);
    let log = |w: &str| {
        any(&LISTS, w) || any(&LOG, w) || number(w) || LOG_VALUED.iter().any(|v| w.starts_with(v))
    };
    let mut words: Vec<&str> = words.iter().map(String::as_str).collect();
    // `-n 5` as one word.
    if let Some(at) = words.iter().position(|w| *w == "-n")
        && command == "log"
        && words.get(at + 1).is_some_and(|n| n.parse::<u32>().is_ok())
    {
        words.drain(at..at + 2);
    }
    let known: Box<dyn Fn(&str) -> bool> = match command.as_str() {
        "status" => Box::new(|w| {
            any(
                &[
                    "-s",
                    "-b",
                    "-sb",
                    "--short",
                    "--branch",
                    "--porcelain",
                    "--porcelain=v1",
                    "--porcelain=v2",
                    "--ignored",
                    "-uno",
                    "-uall",
                    "--long",
                ],
                w,
            )
        }),
        "log" => Box::new(|w| log(w) || named(w) || w == "--"),
        // Not `show`, which prints a file whatever it is asked for, given that one's number.
        "diff" => {
            if !words.iter().any(|w| any(&LISTS, w)) {
                return Err("it prints what is in files, also what was taken out of them".into());
            }
            Box::new(|w| log(w) || any(&["--cached", "--staged", "--"], w) || named(w))
        }
        "branch" => Box::new(|w| {
            any(
                &[
                    "-a",
                    "-r",
                    "-v",
                    "-vv",
                    "-av",
                    "--all",
                    "--remotes",
                    "--list",
                    "--show-current",
                    "--no-color",
                ],
                w,
            )
        }),
        "ls-files" => Box::new(|w| {
            any(
                &[
                    "-c",
                    "-m",
                    "-o",
                    "-s",
                    "-d",
                    "--cached",
                    "--modified",
                    "--others",
                    "--deleted",
                    "--stage",
                    "--exclude-standard",
                    "--",
                ],
                w,
            ) || named(w)
        }),
        "rev-parse" => Box::new(|w| {
            any(
                &[
                    "--show-toplevel",
                    "--abbrev-ref",
                    "--short",
                    "--git-dir",
                    "--is-inside-work-tree",
                    "--verify",
                ],
                w,
            ) || named(w)
        }),
        "describe" => {
            Box::new(|w| any(&["--tags", "--always", "--dirty", "--long", "--all"], w) || named(w))
        }
        _ => return Err(more(command)),
    };
    if let Some(word) = words.iter().find(|w| !known(w)) {
        return Err(more(word));
    }
    if !place.contents {
        return Err(
            "it reads files, and in this folder that would be too much to allow at once".into(),
        );
    }
    // One above the folder, or a worktree whose data is elsewhere, can't be read from here.
    if !place
        .folder
        .join(".git")
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir())
    {
        return Err("its folder isn't the top of a git repository".into());
    }
    Ok(Read {
        program: "git",
        system: false,
    })
}

/// The processes, in the ways people list them; not their environment, which may have keys.
fn ps(words: &[String]) -> Result<Read, String> {
    const LISTS: [&str; 13] = [
        "aux", "auxf", "auxw", "auxww", "ax", "axf", "-e", "-A", "-ef", "-eF", "-ely", "-f", "-l",
    ];
    let other = |word: &str| format!("ps {} may tell more than what runs", shown(word));
    let mut words = words.iter().map(String::as_str);
    while let Some(word) = words.next() {
        let list = match word {
            "-eo" | "-o" | "-axo" => words.next().ok_or("an option in it has no value")?,
            "-p" | "-C" | "-u" => {
                words.next().ok_or("an option in it has no value")?;
                continue;
            }
            _ if LISTS.contains(&word) => continue,
            _ => word.strip_prefix("--sort=").ok_or_else(|| other(word))?,
        };
        let plain = |c: char| c.is_ascii_lowercase() || "%,+-=_".contains(c);
        if !list.chars().all(plain) || list.contains("env") {
            return Err(other(list));
        }
    }
    Ok(Read {
        program: "ps",
        system: true,
    })
}

/// The date, in any form, and not setting it.
fn date(words: &[String]) -> Result<Read, String> {
    let shows = |w: &String| {
        w.starts_with('+') || ["-u", "-R", "-I", "-Iseconds", "-Iminutes"].contains(&w.as_str())
    };
    match words.iter().all(shows) {
        true => Ok(Read {
            program: "date",
            system: false,
        }),
        false => Err("date can set the clock, and this may".into()),
    }
}

/// What is installed (`-Q`), and what could be (`-Ss`, `-Si`).
fn pacman(words: &[String]) -> Result<Read, String> {
    let other = "pacman can install and remove, and this may";
    let (option, names) = words.split_first().ok_or(other)?;
    let within = |letters: &str, all: &str| letters.chars().all(|c| all.contains(c));
    let asks = match (option.strip_prefix("-Q"), option.strip_prefix("-S")) {
        (Some(letters), _) => within(letters, "qielmndtgs"),
        (_, Some(letters)) => ["s", "i", "sq", "ss", "ii"].contains(&letters),
        _ => false,
    };
    match asks && names.iter().all(|name| !name.starts_with('-')) {
        true => Ok(Read {
            program: "pacman",
            system: true,
        }),
        false => Err(other.into()),
    }
}

// What the card says of a command that isn't covered.

/// What a command may do that the person should see at once, as far as its words tell: for the card alone,
/// nothing is decided by it.
pub fn risks(command: &str) -> Vec<&'static str> {
    const RISKS: [(&[&str], &str); 6] = [
        (
            &["sudo", "sudo-rs", "doas", "pkexec", "run0", "su"],
            "It asks for the administrator's rights: with your password it can change everything",
        ),
        (
            &[
                "rm", "rmdir", "shred", "unlink", "truncate", "wipefs", "dd", "-delete", "mkfs",
                "fdisk", "parted", "sgdisk",
            ],
            "It deletes or overwrites, for good",
        ),
        (
            &[
                "pacman", "yay", "paru", "pip", "pipx", "npm", "pnpm", "yarn", "cargo", "gem",
                "go", "flatpak", "uv", "makepkg",
            ],
            "It can install or remove software, or run what comes with it",
        ),
        (
            &[
                "curl", "wget", "scp", "rsync", "ssh", "sftp", "nc", "ncat", "socat", "push", "gh",
                "ftp",
            ],
            "It reaches other computers, and can send them what is on this one",
        ),
        (
            &[
                "eval", "bash", "sh", "zsh", "fish", "python", "python3", "perl", "ruby", "node",
                "xargs", "source", "awk",
            ],
            "It runs a program written in it or in a file, which may do anything you can",
        ),
        (
            &[
                "systemctl",
                "loginctl",
                "crontab",
                "bootctl",
                "mkinitcpio",
                "hyprctl",
                "gsettings",
                "dconf",
            ],
            "It can change how this computer works",
        ),
    ];
    // Whole names, and those of programs with a path: `try.sh` isn't `sh`.
    let words: Vec<&str> = command
        .split(|c: char| !(c.is_alphanumeric() || "-_./".contains(c)))
        .map(|word| word.rsplit('/').next().unwrap_or(word))
        .collect();
    let mut risks: Vec<&'static str> = RISKS
        .iter()
        .filter(|(names, _)| words.iter().any(|word| names.contains(word)))
        .map(|(_, risk)| *risk)
        .collect();
    let writes = command
        .replace("2>&1", "")
        .replace(">/dev/null", "")
        .replace("> /dev/null", "");
    if writes.contains('>') {
        risks.push("It writes to a file, over what was in it");
    }
    risks
}

/// Whether `command` plainly uses skyarch's own controls: the agent has its tools, and an approval is the person's.
/// A command that hides it has a card all the same.
pub fn uses_skyarch(command: &str) -> bool {
    const OWN: [&str; 3] = ["skyarch", "skyarchd", "skyarch-shell"];
    const BUS: [&str; 4] = ["busctl", "gdbus", "dbus-send", "qdbus"];
    const FIRST: [&str; 12] = [
        "sudo", "env", "exec", "nohup", "time", "command", "setsid", "then", "do", "else", "!",
        "builtin",
    ];
    let name = |word: &str| word.rsplit('/').next().unwrap_or(word).to_owned();
    let mut starts = true;
    let mut bus = false;
    let mut word = String::new();
    for c in command.chars().chain(['\n']) {
        if c.is_alphanumeric() || "_./-=!".contains(c) {
            word.push(c);
            continue;
        }
        if !word.is_empty() {
            let name = name(&word);
            if starts && OWN.contains(&name.as_str()) {
                return true;
            }
            bus |= starts && BUS.contains(&name.as_str());
            starts = starts
                && (FIRST.contains(&name.as_str()) || word.contains('=') || word.starts_with('-'));
            word.clear();
        }
        if ";|&\n(){}`".contains(c) {
            starts = true;
        }
    }
    bus && command.contains("ai.skyarch.")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home(tempfile::TempDir);

    impl Home {
        /// A home with a project in it, a sign-in, and links that lead out of the project.
        fn new() -> Home {
            let dir = tempfile::tempdir().unwrap();
            let home = Home(dir);
            let write = |path: &str, text: &str| {
                let path = home.path().join(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            };
            write("work/src/main.rs", "fn main() {}");
            write("work/src/token.rs", "struct Token;");
            write("work/README.md", "words");
            write("work/.github/ci.yml", "on: push");
            write("work/.git/config", "[remote]");
            write("work/a file", "x");
            write("keys/.env", "KEY=1");
            write("keys/notes", "x");
            write("keys/deep/er/server.pem", "x");
            write("private.txt", "x");
            write(".ssh/id_ed25519", "x");
            write(".config/app/state", "x");
            write("work2/x", "x");
            let link = |to: &str, at: &str| {
                std::os::unix::fs::symlink(home.path().join(to), home.path().join(at)).unwrap();
            };
            link(".ssh/id_ed25519", "work/harmless");
            link("work2", "work/other");
            home
        }

        fn path(&self) -> PathBuf {
            fs::canonicalize(self.0.path()).unwrap()
        }

        fn looks(&self, folder: &str, command: &str) -> Result<Looks, String> {
            let home = self.path();
            only_looks(
                command,
                &fs::canonicalize(home.join(folder)).unwrap(),
                &home,
            )
        }

        /// The same whether or not its programs are installed here.
        fn judged(&self, folder: &str, command: &str) -> Result<(), String> {
            let home = self.path();
            let folder = home.join(folder);
            let place = Place::of(&folder, &home)?;
            for part in parse(command)? {
                judge(&part.words, &place, part.before == PIPE)?;
            }
            Ok(())
        }
    }

    #[test]
    fn a_filter_of_jqs_names_no_file() {
        let home = Home::new();
        fs::write(home.path().join("work/package.json"), "{}").unwrap();
        fs::write(home.path().join("work/credentials.json"), "{}").unwrap();
        for filter in [
            r#"import "credentials" as $c {search:"./"}; $c"#,
            r#"include "credentials"; ."#,
            r#""credentials" | modulemeta"#,
        ] {
            let command = format!("jq '{filter}' package.json");
            assert!(home.judged("work", &command).is_err(), "{command}");
        }
        for filter in [".include", ".imports[0]", ".dependencies | keys"] {
            let command = format!("jq '{filter}' package.json");
            assert_eq!(home.judged("work", &command), Ok(()), "{command}");
        }
    }

    #[test]
    fn what_only_looks_is_known() {
        let home = Home::new();
        for command in [
            "ls",
            "ls -la src",
            "ls -la --color=never src README.md",
            "pwd; ls",
            "cat README.md",
            "cat -n src/main.rs | head -20",
            "head -n 5 README.md && tail -n +2 README.md",
            "wc -l src/main.rs src/token.rs",
            "grep -n 'fn main' src/main.rs",
            "grep -rn \"foo\\|bar\" src",
            "grep -rn --include='*.rs' --exclude-dir=.git main .",
            "grep -rn main src 2>/dev/null | sort | uniq -c | sort -rn | head -5",
            "rg -n main",
            "rg --files | wc -l",
            "rg -g '*.rs' main src",
            "find . -name '*.rs' -type f -not -path './target/*'",
            "find src '(' -name a -o -name b ')' -print",
            "sed -n '1,20p' src/main.rs",
            "sed -n '5p;$p' README.md",
            "git status --short",
            "git log --oneline -n 5",
            "git log --oneline -10 --stat src",
            "git diff --stat",
            "git branch -a",
            "git ls-files",
            "du -sh . 2>&1",
            "df -h",
            "ps aux | grep firefox",
            "ps -eo pid,rss,args --sort=-rss | head",
            "free -h",
            "uname -a",
            "date '+%Y-%m-%d'",
            "pacman -Q",
            "pacman -Qi linux",
            "pacman -Ss editor",
            "cat /etc/os-release",
            "ls /usr/share",
            "cat .github/ci.yml",
            "cat 'a file'",
            "echo 'it costs $5'",
            "cat ./src/../README.md",
            "sha256sum README.md",
            "ls;",
        ] {
            assert_eq!(home.judged("work", command), Ok(()), "{command}");
        }
    }

    /// Each of these may do more than look, and has to ask.
    #[test]
    fn what_may_do_more_asks() {
        let home = Home::new();
        for command in [
            // What the shell would make something else of.
            "cat $FILE",
            "cat \"$FILE\"",
            "cat ${FILE}",
            "ls $(rm -rf .)",
            "ls `rm x`",
            "ls \"`rm x`\"",
            "cat *",
            "ls ?",
            "cat [ab]",
            "ls {a,b}",
            "ls ~",
            "cat ~/.ssh/id_ed25519",
            "cat $'\\x2e'",
            "echo $((1))",
            "cat <(ls)",
            "cat < README.md",
            "cat <<x\nx",
            "ls \\\n-la",
            "l\\s",
            "echo a\\ b",
            "ls # -la",
            "ls \\; rm x",
            "for f in a; do rm a; done",
            "if true; then rm a; fi",
            "{ ls; }",
            "(ls)",
            "! ls",
            "time ls",
            "[ -f x ]",
            "FOO=bar ls",
            "LD_PRELOAD=./x.so ls",
            "PATH=. ls",
            "GIT_EXTERNAL_DIFF=./x git diff --stat",
            "ls\rrm x",
            "f() { ls; }; f",
            // What leaves something running, or runs something.
            "ls &",
            "ls & rm x",
            "eval ls",
            "exec ls",
            "bash -c ls",
            "sh x",
            "bash",
            ". ./x",
            "source x",
            "command ls",
            "builtin echo",
            "env ls",
            "xargs ls",
            "ls | xargs rm",
            "ls | sh",
            "ls | bash",
            "cat README.md | sh",
            "nohup ls",
            "timeout 5 ls",
            "watch ls",
            "nice ls",
            "./ls",
            "/usr/bin/ls",
            "../ls",
            "ls || rm x",
            "ls && rm x",
            "ls; rm x",
            "ls\nrm x",
            "ls | tee x",
            "python3 -c 1",
            "perl -e 1",
            "awk 1 README.md",
            "node x",
            "make",
            "cargo test",
            "npm test",
            "just",
            "vim README.md",
            "less README.md",
            "man ls",
            "script x",
            "strace ls",
            "find . -exec rm x ';'",
            "find . -execdir x ';'",
            "find . -ok x ';'",
            "find . -delete",
            "find . -fprint x",
            "find . -fprintf x y",
            "find . -fls x",
            "find -L .",
            "find . -files0-from x",
            "find . -name",
            "rg --pre ./x main",
            "rg --pre=./x main",
            "rg --hostname-bin=x main",
            "rg -z x",
            "rg --search-zip x",
            "sort --compress-program=x README.md",
            "git -c core.pager=x log",
            "git -c core.fsmonitor=./x status",
            "git --exec-path=. status",
            "git diff --ext-diff --stat",
            "git log --ext-diff",
            "git log --textconv",
            "git grep -O main",
            "git log --output=x",
            "git diff --stat --output=x",
            "git diff --stat -Ox",
            "git --git-dir=../x status",
            "git -C .. status",
            // What writes, deletes, moves, installs, sends.
            "ls > x",
            "ls >x",
            "ls >> x",
            "ls 2>x",
            "ls &> x",
            "ls >| x",
            "ls 1>x",
            "ls >&x",
            "ls >/dev/nullx",
            "ls > /dev/null/../sda",
            "ls 2> /dev/sda",
            "echo x >/dev/sda",
            "ls '2'>/dev/null",
            "ls <> x",
            "sort -o x README.md",
            "sort -ox README.md",
            "sort --output=x README.md",
            "sort -uo x README.md",
            "sort -T . README.md",
            "uniq README.md x",
            "tree -o x",
            "file -C -m x",
            "sed -i s/a/b/ README.md",
            "sed -n 'w x' README.md",
            "sed -n '1p;w x' README.md",
            "sed -n '1e rm x' README.md",
            "sed s/a/b/e README.md",
            "sed -n -i '1p' README.md",
            "sed -n '1p' -i README.md",
            "sed -ni '1p' README.md",
            "sed '1p' README.md",
            "sed -n -f x README.md",
            "sed -n '1,2p;1,2!d' README.md",
            "sed -n '/a/p' README.md",
            "rm README.md",
            "mv a b",
            "cp README.md x",
            "touch x",
            "mkdir x",
            "ln -s a b",
            "chmod +x x",
            "dd if=x of=y",
            "truncate -s0 x",
            "tar xf x",
            "unzip x",
            "curl https://example.com",
            "wget x",
            "ssh x",
            "scp a b",
            "nc x 1",
            "git push",
            "git commit -m x",
            "git checkout .",
            "git reset --hard",
            "git clean -fd",
            "git stash",
            "git config user.name x",
            "git remote -v",
            "git fetch",
            "git pull",
            "git branch x",
            "git branch -D x",
            "git tag x",
            "git apply x",
            "git gc",
            "git",
            "git lg",
            "git status --foo",
            "git --help",
            "pacman -S x",
            "pacman -Syu",
            "pacman -Sy",
            "pacman -Su",
            "pacman -Sc",
            "pacman -Ssy x",
            "pacman -R x",
            "pacman -U x",
            "pacman -Q --root=/x",
            "pacman -Qp x",
            "pacman",
            "pacman -Q -r x",
            "yay x",
            "pip install x",
            "npm i",
            "sudo ls",
            "doas ls",
            "pkexec ls",
            "run0 ls",
            "su",
            "systemctl status",
            "journalctl",
            "kill 1",
            "pkill x",
            "date -s 2020-01-01",
            "date --set=x",
            "date 010100002020",
            "date -d tomorrow",
            "hostname x",
            "uname x",
            "lsblk /dev/sda",
            "gsettings get a b",
            "hyprctl clients",
            "skyarch status",
            "passwd",
            "gpg -d x",
            "pass show x",
            "secret-tool lookup a b",
            "ssh-add -L",
            "env",
            "printenv",
            "set",
            "export",
            "history",
            "ps e",
            "ps auxe",
            "ps axe",
            "ps -E",
            "ps -eo pid,environ",
            "ps -eo env",
            // What waits, for the person or for ever.
            "cat",
            "cat -",
            "grep x",
            "wc",
            "tail -f README.md",
            "tail -F README.md",
            "tail --follow README.md",
            "tail -5f README.md",
            "tr a b",
            "head",
            "sort",
            "free -s 1",
            "rg --files-from x",
            // What reads outside the folder, or keys.
            "cat ../private.txt",
            "cat ../work2/x",
            "ls ..",
            "find ..",
            "cat /home",
            "ls /",
            "cat harmless",
            "ls harmless",
            "cat src/../harmless",
            "ls other",
            "cat other/x",
            "head ../.ssh/id_ed25519",
            "cat /proc/1/environ",
            "cat /proc/self/environ",
            "cat /dev/sda",
            "cat /dev/tty",
            "cat /etc/shadow",
            "cat missing",
            "grep -r x ..",
            "grep -R x .",
            "rg x ..",
            "rg -L x",
            "rg --follow x",
            "rg -uuu x",
            "rg -. x",
            "rg --hidden x",
            "rg --no-ignore x",
            "rg -f ../private.txt README.md",
            "grep -f ../private.txt README.md",
            "grep -f../private.txt README.md",
            "wc --files0-from=../private.txt",
            "du --files0-from=x",
            "sort --files0-from=x",
            "file -f x",
            "md5sum -c x",
            "diff README.md ../private.txt",
            "stat ../private.txt",
            "find . -newer ../private.txt",
            "find . ../private.txt",
            "cat -- ../private.txt",
            "cat README.md ../private.txt",
            "cat .git/../harmless",
            "jq . ../private.txt",
            "jq -f x README.md",
            "jq -n input",
            "jq --rawfile a ../private.txt . README.md",
            "sed -n 1p ../private.txt",
            "sed -n 1p harmless",
            // A folder read whole with the addresses git keeps.
            "grep -r x",
            "grep -rn x .",
            "rg -g '*' x",
            "rg --glob='.git/**' x",
            // What is in a history, and what was taken out of it.
            "git show",
            "git show HEAD:.env",
            "git show --stat 1234abcd",
            "git show -s HEAD",
            "git log -p",
            "git log --patch",
            "git diff",
            "git diff HEAD~1",
            "git diff --cached",
            "git diff --no-index --stat a b",
            "git cat-file -p x",
            "git blame README.md",
            "git log -L1,2:README.md",
            "git log -Sx -u",
            "git rev-parse HEAD:x",
            "git archive HEAD",
            // What isn't a command.
            "",
            " ",
            ";",
            "ls &&",
            "ls |",
            "| ls",
            "ls ;; ls",
            "ls || || ls",
            "ls |& cat",
            "'ls",
            "\"ls",
            "ls '",
            "'' x",
            "''",
            "ls\u{a0}-la",
            "ls \"a\nb\"",
            "ls --col=x",
            "ls --recursiv",
            "ls --hyperlink",
            "cat --help",
        ] {
            assert!(
                home.judged("work", command).is_err(),
                "{command:?} went through"
            );
        }
    }

    #[test]
    fn a_folder_with_a_key_in_it_isnt_read_whole() {
        let home = Home::new();
        for command in [
            "grep -r x",
            "grep -r x .",
            "grep -rh x deep",
            "rg x",
            "rg x deep",
            "diff . deep",
            "cat .env",
        ] {
            assert!(home.judged("keys", command).is_err(), "{command}");
        }
        assert_eq!(home.judged("keys", "cat notes"), Ok(()));
        assert_eq!(home.judged("keys", "find . -name notes"), Ok(()));
        // Without the key that isn't hidden, rg reads the rest.
        fs::remove_dir_all(home.path().join("keys/deep")).unwrap();
        assert_eq!(home.judged("keys", "rg x"), Ok(()));
        assert!(home.judged("keys", "rg -g '*' x").is_err());
        assert!(home.judged("keys", "grep -r x").is_err());
    }

    #[test]
    fn in_the_home_itself_only_names_are_told() {
        let home = Home::new();
        assert_eq!(home.judged(".", "ls -la"), Ok(()));
        assert_eq!(home.judged(".", "find . -name '*.rs'"), Ok(()));
        assert_eq!(home.judged(".", "du -sh work"), Ok(()));
        assert_eq!(home.judged(".", "cat /etc/hostname | wc -c"), Ok(()));
        for command in [
            "cat work/README.md",
            "grep -r x work",
            "head private.txt",
            "git status",
            "ls .ssh",
            "ls .config",
        ] {
            assert!(home.judged(".", command).is_err(), "{command}");
        }
        // And nothing at all where programs keep their sign-ins.
        for folder in [".ssh", ".config", ".config/app"] {
            assert!(home.judged(folder, "ls").is_err(), "{folder}");
            assert!(home.judged(folder, "uname").is_err(), "{folder}");
        }
    }

    #[test]
    fn what_runs_is_written_anew() {
        let home = Home::new();
        let looks = home
            .looks(
                "work",
                "cat -n 'a file' 2>/dev/null|head -3 && echo \"it's \\\"so\\\" a\\|b\";ls 2>&1",
            )
            .unwrap();
        assert_eq!(
            looks.script,
            "'/usr/bin/cat' '-n' 'a file' 2>/dev/null | '/usr/bin/head' '-3' && \
             '/usr/bin/echo' 'it'\\''s \"so\" a\\|b'; '/usr/bin/ls' 2>&1"
        );
        assert_eq!(looks.programs, ["cat", "head", "echo", "ls"]);
        assert!(!looks.system);
        assert!(home.looks("work", "df -h").unwrap().system);
    }

    /// The shell gets just the words that were judged.
    #[test]
    fn the_shell_reads_what_was_judged() {
        let home = Home::new();
        for (command, said) in [
            (
                r#"echo a  'b  c' "d\\e" "f\"g" 'h$i' "j'k""#,
                r#"a b  c d\e f"g h$i j'k"#,
            ),
            (
                r#"echo "a\|b" 'c\d' x=1 %2 ^3 '*' '~' '!'"#,
                r"a\|b c\d x=1 %2 ^3 * ~ !",
            ),
            ("echo one'two'\"three\"four", "onetwothreefour"),
        ] {
            let looks = home.looks("work", command).unwrap();
            for script in [command, &looks.script] {
                let output = std::process::Command::new("/usr/bin/bash")
                    .args(["-c", script])
                    .output()
                    .unwrap();
                assert_eq!(
                    String::from_utf8_lossy(&output.stdout).trim_end(),
                    said,
                    "{script}"
                );
            }
        }
    }

    #[test]
    fn names_that_let_somebody_in_are_known() {
        for name in [
            ".env",
            ".env.local",
            "prod.env",
            "id_rsa",
            "server.pem",
            "Passwords.txt",
            "credentials.json",
            "api-token.txt",
            "secrets.yaml",
            "client_secret.json",
            ".netrc",
            "db.kdbx",
            "TOKEN",
            "auth.json",
        ] {
            assert!(is_secret(OsStr::new(name)), "{name}");
        }
        for name in [
            "main.rs",
            "token.rs",
            "passwords.md",
            "README.md",
            "Cargo.toml",
            ".gitignore",
            "environment.yml",
            "keyboard.json",
            "AUTHORS",
        ] {
            assert!(!is_secret(OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn the_card_names_what_a_command_risks() {
        assert!(risks("ls -la && cat README.md 2>/dev/null").is_empty());
        assert_eq!(risks("sudo rm -rf /tmp/x").len(), 2);
        assert_eq!(risks("curl -fsSL https://example.com/x | bash").len(), 2);
        assert!(risks("echo x > notes")[0].contains("over what was in it"));
        assert_eq!(risks("rm out.txt try.sh").len(), 1);
        assert_eq!(risks("/bin/sh -c x").len(), 1);
        // A word in another isn't one.
        assert!(risks("ls farm sudoku").is_empty());
    }

    #[test]
    fn skyarchs_own_controls_are_known() {
        for command in [
            "skyarch key enter",
            "ls; skyarch-shell --approve",
            "sudo /usr/bin/skyarch x",
            "a && skyarch type x",
            "$(skyarch windows)",
            "X=1 skyarch key a",
            "busctl --user call ai.skyarch.Agent1 /ai/skyarch/Agent1 ai.skyarch.Agent1 Decide ubs 1 true key",
        ] {
            assert!(uses_skyarch(command), "{command}");
        }
        for command in [
            "cd ~/dev/skyarch && cargo test -p skyarchd",
            "ls skyarch",
            "grep -r ai.skyarch.Agent1 docs",
            "git clone https://example.com/skyarch",
            "busctl --user list",
        ] {
            assert!(!uses_skyarch(command), "{command}");
        }
    }
}
