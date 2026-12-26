//! Which apps the agent may start without asking: starting one runs the command in its desktop entry, and an entry in
//! the person's own folder is a file like any other, that the agent can write with a text editor.
//!
//! - Free are entries that nobody can change without being the administrator, as a package manager puts them, what
//!   Flatpak exports for the person alone, and skyarch's own.
//! - Any other needs the person's hand once, with its command on the card. What they agreed to is remembered by what
//!   the entry does and by the scripts it names ([`mark`]): changed, it is asked about again.
//! - That memory is a file sealed with a secret in the keyring. A file that somebody else wrote agrees to nothing.
//!   Without a keyring that is open, it is kept until the daemon ends.
//! - What is started is the very entry that was judged ([`may_start`]).
//!
//! Other programs start entries too: a file manager the app for a file, the person from their menu. So an entry
//! that comes or changes while the agent works is asked about before the agent does anything else ([`came`]), or as
//! the last request ends ([`left`]). What starts without anybody's doing is in [`crate::startup`].

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::fs::{Access, access};
use sha2::{Digest, Sha256};
use skyarch_apps::App;

use crate::approvals::{Asking, Fact};
use crate::settled::visible;
use crate::software::fact;
use crate::startup::State;

/// The packaged entry of skyarch's own with this name.
macro_rules! own {
    ($name:literal) => {
        (
            concat!("ai.skyarch.", $name, ".desktop"),
            include_str!(concat!(
                "../../../config/applications/ai.skyarch.",
                $name,
                ".desktop"
            )),
        )
    };
}

/// skyarch's own entries, as they are packaged.
const OWN: [(&str, &str); 22] = [
    own!("Links"),
    own!("Settings.About"),
    own!("Settings.Agents"),
    own!("Settings.Api"),
    own!("Settings.Appearance"),
    own!("Settings.Bluetooth"),
    own!("Settings.Defaults"),
    own!("Settings.Display"),
    own!("Settings.Keyboard"),
    own!("Settings.Local"),
    own!("Settings.Network"),
    own!("Settings.Power"),
    own!("Settings.Region"),
    own!("Settings.Shortcuts"),
    own!("Settings.Skills"),
    own!("Settings.Features"),
    own!("Settings.Sound"),
    own!("Settings.Updates"),
    own!("Settings.Voice"),
    own!("Settings"),
    own!("Shell.Setup"),
    own!("Shell"),
];

/// The lines of an entry that say what is run, by their keys. The others are names in other languages, pictures and
/// the like, which an app may change with every update.
const DOES: [&str; 7] = [
    "Name",
    "Exec",
    "TryExec",
    "Path",
    "Terminal",
    "DBusActivatable",
    "Hidden",
];

/// An entry that the person hasn't agreed to yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unagreed {
    pub path: PathBuf,
    pub name: String,
    /// The commands it runs, the first what a plain start does.
    pub commands: Vec<String>,
    /// The files that those name and that the agent can write.
    files: Vec<PathBuf>,
    /// It takes the place of an app of the system's with the same file name.
    hides: bool,
    /// The person agreed to it as it was before.
    changed: bool,
    mark: String,
    /// The whole entry.
    text: String,
}

/// Where programs and entries are looked for.
#[derive(Debug, Clone)]
pub struct Around {
    /// The folders of programs, for each of those who may look one up.
    pub paths: Vec<Vec<PathBuf>>,
    pub home: PathBuf,
    /// Where skyarch's own programs are.
    own: Option<PathBuf>,
    /// The person's own Flatpak installation.
    flatpak: PathBuf,
    /// The folders of entries, the person's first.
    entries: Vec<PathBuf>,
}

impl Around {
    /// As it is for `compositor`, which starts the apps.
    pub fn here(compositor: Option<u32>) -> Around {
        let split = |paths: &std::ffi::OsStr| std::env::split_paths(paths).collect();
        let mut paths: Vec<Vec<PathBuf>> = Vec::new();
        paths.extend(std::env::var_os("PATH").map(|p| split(&p)));
        let its = compositor.and_then(|pid| variable_of(pid, "PATH"));
        paths.extend(its.map(|p| split(p.as_ref())));
        let data = skyarch_apps::data_home();
        Around {
            paths,
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default(),
            own: std::env::current_exe()
                .ok()
                .and_then(|program| Some(program.parent()?.to_owned())),
            flatpak: std::env::var_os("FLATPAK_USER_DIR")
                .map_or_else(|| data.join("flatpak"), PathBuf::from),
            entries: skyarch_apps::entry_folders(),
        }
    }

    /// Whether the entry `text` at `path`, with the ID `id`, needs no agreement.
    fn is_free(&self, id: &str, path: &Path, text: &str) -> bool {
        let Ok(real) = path.canonicalize() else {
            return false;
        };
        let commands = skyarch_apps::commands_in(text);
        if out_of_reach(&real) {
            return !commands.iter().any(|c| self.runs_reachable(c));
        }
        self.is_exported(&real, &commands) || self.is_own(id, text)
    }

    /// Whether the program that `command` starts is a file the agent can write, though its entry isn't.
    fn runs_reachable(&self, command: &str) -> bool {
        let words = skyarch_apps::words(command);
        let mut words = words.iter().skip_while(|w| {
            ["env", "/usr/bin/env"].contains(&w.as_str()) || w.starts_with('-') || w.contains('=')
        });
        let Some(program) = words.next() else {
            return false;
        };
        self.found(program)
            .iter()
            .any(|found| found.canonicalize().is_ok_and(|real| !out_of_reach(&real)))
    }

    /// The files that `program` means to each who may start it.
    fn found(&self, program: &str) -> Vec<PathBuf> {
        if program.contains('/') {
            return vec![PathBuf::from(program)];
        }
        let runs = |path: &PathBuf| {
            fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        };
        let first = |folders: &Vec<PathBuf>| folders.iter().map(|f| f.join(program)).find(runs);
        self.paths.iter().filter_map(first).collect()
    }

    /// Whether the entry at `real` is what Flatpak exports of an app that is installed for the person alone: it runs
    /// that app in its sandbox, with the words for it that stand in the app's own entry, which Flatpak made this one
    /// from. An app's files are as they were installed: no time is on them, as an editor would leave.
    fn is_exported(&self, real: &Path, commands: &[String]) -> bool {
        let app = self.flatpak.canonicalize().ok().and_then(|flatpak| {
            let apps = flatpak.join("app");
            let mut below = real.strip_prefix(&apps).ok()?.components();
            let app = below.next()?.as_os_str().to_str()?.to_owned();
            // <architecture>/<branch>/<commit>
            let deployed: PathBuf = below.by_ref().take(3).collect();
            let name = below.as_path().strip_prefix("export/share/applications");
            let origin = apps.join(&app).join(deployed);
            let origin = origin.join("files/share/applications").join(name.ok()?);
            Some((app, origin))
        });
        let Some((app, origin)) = app else {
            return false;
        };
        let installed = fs::symlink_metadata(&origin).is_ok_and(|m| m.is_file() && m.mtime() <= 1);
        let origin = match installed {
            true => fs::read_to_string(&origin).unwrap_or_default(),
            false => String::new(),
        };
        let said: Vec<Vec<String>> = skyarch_apps::commands_in(&origin)
            .iter()
            .map(|command| {
                let words = command.split_whitespace().skip(1);
                let words = words.filter(|word| !word.starts_with('%'));
                words.map(str::to_owned).collect()
            })
            .collect();
        !commands.is_empty()
            && commands.iter().all(|command| {
                // It writes no quotes and nothing for a shell.
                if command.contains(|c: char| !c.is_ascii_alphanumeric() && !" /._-=@%".contains(c))
                {
                    return false;
                }
                let words: Vec<&str> = command.split_whitespace().collect();
                let [program, "run", rest @ ..] = words.as_slice() else {
                    return false;
                };
                let known = |word: &&str| {
                    word.starts_with("--branch=")
                        || word.starts_with("--arch=")
                        || word.starts_with("--command=")
                        || *word == "--file-forwarding"
                };
                let mut rest = rest.iter().copied().skip_while(known);
                ["flatpak", "/usr/bin/flatpak"].contains(program)
                    && !self.runs_reachable(program)
                    && rest.next() == Some(app.as_str())
                    && {
                        let its = |word: &&str| !word.starts_with('%') && !word.starts_with("@@");
                        let its: Vec<&str> = rest.filter(its).collect();
                        its.is_empty() || said.iter().any(|said| *said == its)
                    }
            })
    }

    /// Whether it is one of skyarch's own, which a build for its makers puts into the person's folder, with the
    /// programs beside the daemon.
    fn is_own(&self, id: &str, text: &str) -> bool {
        let Some(folder) = &self.own else {
            return false;
        };
        let Some((_, packaged)) = OWN.iter().find(|(own, _)| *own == id) else {
            return false;
        };
        let there = format!("Exec={}/skyarch-", folder.display());
        text.replace(&there, "Exec=skyarch-") == *packaged
            && skyarch_apps::commands_in(text).iter().all(|command| {
                let program = skyarch_apps::words(command).into_iter().next();
                let found = program.map(|p| self.found(&p)).unwrap_or_default();
                !found.is_empty()
                    && found
                        .iter()
                        .all(|p| p.parent() == Some(folder) && is_built(p))
            })
    }

    /// The files that `commands` run and that the agent can write, by their names there: programs, scripts that say
    /// they are one, and in each command the first other file, which is what an interpreter gets (`python3 a.py`), or
    /// every one where its output goes on to another command (`cat a b | sh`). One that an app only reads after that,
    /// or that output goes to, may change with every use of it.
    fn files(&self, commands: &[String], text: &str) -> Vec<PathBuf> {
        let mut folders = vec![self.home.clone()];
        folders.extend(values(text, "Path").map(PathBuf::from));
        let mut files = Vec::new();
        let within = |file: &PathBuf| {
            file.is_file() && file.canonicalize().is_ok_and(|real| !out_of_reach(&real))
        };
        let mut look = |word: &str, plain: &mut bool| {
            let word = word.strip_prefix("file://").unwrap_or(word);
            let homely = ["~/", "$HOME/", "${HOME}/"]
                .iter()
                .find_map(|home| word.strip_prefix(home));
            let mut named = match homely {
                Some(below) => vec![self.home.join(below)],
                // An absolute one stays what it is.
                None => folders.iter().map(|folder| folder.join(word)).collect(),
            };
            named.extend(self.found(word));
            named.retain(within);
            for file in named {
                let runs = is_run(&file);
                if runs || !*plain {
                    files.push(file);
                }
                *plain |= !runs;
            }
        };
        for command in commands {
            // Also what stands within the quotes of `sh -c`.
            let command = command.replace("||", ";");
            for part in command.split_inclusive([';', '&', '|', '\n']) {
                let goes_on = part.ends_with('|');
                let part = part.trim_end_matches([';', '&', '|', '\n']);
                let mut plain = false;
                let mut before = ' ';
                for piece in
                    part.split_inclusive(|c: char| c.is_whitespace() || "\"'`()<>=".contains(c))
                {
                    let word = piece
                        .trim_end_matches(|c: char| c.is_whitespace() || "\"'`()<>=".contains(c));
                    if !word.is_empty() && before != '>' {
                        plain &= !goes_on;
                        look(word, &mut plain);
                    }
                    let after = piece[word.len()..].trim();
                    if !word.is_empty() || !after.is_empty() {
                        before = after.chars().last().unwrap_or(' ');
                    }
                }
            }
            // And a name with spaces in it.
            let mut plain = false;
            for word in skyarch_apps::words(&command) {
                if word.contains(' ') {
                    look(&word, &mut plain);
                }
            }
        }
        files.sort();
        files.dedup();
        files
    }

    /// The entry `text` at `path`, as one to agree to.
    fn unagreed(&self, path: &Path, text: &str, commands: Vec<String>) -> Unagreed {
        let files = self.files(&skyarch_apps::commands_in(text), text);
        let mut folders = self.entries.iter();
        let id = folders
            .by_ref()
            .find_map(|folder| path.strip_prefix(folder).ok());
        // Of the folders after its own.
        let hides = id.is_some_and(|id| {
            folders.any(|folder| {
                let there = folder.join(id);
                there.canonicalize().is_ok_and(|real| out_of_reach(&real))
            })
        });
        Unagreed {
            path: path.to_owned(),
            name: values(text, "Name").next().unwrap_or_default().to_owned(),
            commands,
            mark: mark(path, text, &files),
            files,
            hides,
            changed: false,
            text: text.to_owned(),
        }
    }
}

/// The values of `key` in the entry `text`.
fn values<'t>(text: &'t str, key: &str) -> impl Iterator<Item = &'t str> {
    text.lines().filter_map(move |line| {
        let (is, value) = line.trim().split_once('=')?;
        (is.trim() == key).then(|| value.trim())
    })
}

/// The variable `name` that process `pid` was started with.
pub fn variable_of(pid: u32, name: &str) -> Option<String> {
    let all = fs::read(format!("/proc/{pid}/environ")).ok()?;
    let value = all.split(|b| *b == 0).find_map(|var| {
        var.strip_prefix(name.as_bytes())
            .and_then(|var| var.strip_prefix(b"="))
    })?;
    String::from_utf8(value.to_vec()).ok()
}

/// Whether nothing that runs as the person can change what is at `path`, which has no links in it: neither the file
/// nor a folder it is in is theirs, or open to them.
pub fn out_of_reach(path: &Path) -> bool {
    let own = rustix::process::geteuid().as_raw();
    path.ancestors().all(|part| {
        fs::metadata(part).is_ok_and(|m| m.uid() != own) && access(part, Access::WRITE_OK).is_err()
    })
}

/// Whether the file says that it is to be run.
pub fn is_run(path: &Path) -> bool {
    let mut start = [0; 2];
    fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
        || File::open(path).is_ok_and(|mut file| file.read_exact(&mut start).is_ok())
            && start == *b"#!"
}

/// Whether the file is a built program, which no text editor writes.
pub fn is_built(path: &Path) -> bool {
    let mut start = [0; 4];
    File::open(path).is_ok_and(|mut file| file.read_exact(&mut start).is_ok())
        && start == *b"\x7fELF"
}

/// What the entry `text` at `path` does, as one word: another where it runs something else, or where one of the
/// scripts among `files` changed. A built program may change, as many bring themselves up to date.
fn mark(path: &Path, text: &str, files: &[PathBuf]) -> String {
    let mut all = Sha256::new();
    let mut add = |part: &[u8]| {
        all.update((part.len() as u64).to_le_bytes());
        all.update(part);
    };
    add(path.as_os_str().as_encoded_bytes());
    for line in text.lines().map(str::trim) {
        let key = line.split('=').next().unwrap_or_default().trim();
        if line.starts_with('[') || DOES.contains(&key) {
            add(line.as_bytes());
        }
    }
    for file in files {
        add(file.as_os_str().as_encoded_bytes());
        match is_built(file) {
            true => add(b"built"),
            false => add(content(file).as_bytes()),
        }
    }
    hex(&all.finalize())
}

/// What tells one state of a file from another without reading it: its device, number and size, and when anything
/// of it last changed, which no program can set.
type Stamp = (u64, u64, u64, i64, i64);

/// The digest of a file's content. Read again only when it changed, as this is asked before each click.
fn content(file: &Path) -> String {
    static KNOWN: Mutex<Option<HashMap<PathBuf, (Stamp, String)>>> = Mutex::new(None);
    let read = || {
        let mut from = File::open(file)?;
        let meta = from.metadata()?;
        let stamp = (
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.ctime(),
            meta.ctime_nsec(),
        );
        let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
        let known = known.get_or_insert_default();
        if let Some((_, digest)) = known.get(file).filter(|(was, _)| *was == stamp) {
            return Ok(digest.clone());
        }
        let mut all = Sha256::new();
        io::copy(&mut from, &mut all)?;
        let digest = hex(&all.finalize());
        // Changed within the clock's step, it would keep its stamp.
        let age = meta.modified()?.elapsed().unwrap_or_default();
        if age > std::time::Duration::from_secs(1) {
            known.insert(file.to_owned(), (stamp, digest.clone()));
        }
        Ok::<_, io::Error>(digest)
    };
    match read() {
        Ok(digest) => digest,
        // One that can't be read is never one that was agreed to.
        Err(e) => format!("{e} {:?}", std::time::SystemTime::now()),
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// HMAC-SHA256 (RFC 2104).
fn sealed(key: &[u8], text: &[u8]) -> String {
    let mut block = [0; 64];
    match key.len() > block.len() {
        true => block[..32].copy_from_slice(&Sha256::digest(key)),
        false => block[..key.len()].copy_from_slice(key),
    }
    let with = |pad: u8, rest: &[u8]| {
        let mut all = Sha256::new();
        all.update(block.map(|b| b ^ pad));
        all.update(rest);
        all.finalize()
    };
    hex(&with(0x5c, &with(0x36, text)))
}

/// What the person agreed to: the mark of each entry, by its path.
#[derive(Debug, Default)]
struct Memory {
    agreed: HashMap<PathBuf, String>,
    /// What was agreed to before the daemon started is known.
    loaded: bool,
    /// Something was agreed to that isn't in the file yet.
    unsaved: bool,
}

impl Memory {
    /// Reads `file`, sealed with what `key` gives. Tries again the next time while the keyring is locked.
    fn load(&mut self, file: &Path, key: &dyn Fn() -> Option<String>) {
        if self.loaded {
            return;
        }
        let Ok(text) = fs::read_to_string(file) else {
            self.loaded = true;
            return;
        };
        let Some(key) = key() else {
            return;
        };
        self.loaded = true;
        let agreed = text.split_once('\n').and_then(|(seal, agreed)| {
            (seal == sealed(key.as_bytes(), agreed.as_bytes())).then_some(agreed)
        });
        match agreed.and_then(|a| serde_json::from_str::<HashMap<PathBuf, String>>(a).ok()) {
            Some(before) => {
                for (path, mark) in before {
                    self.agreed.entry(path).or_insert(mark);
                }
            }
            None => eprintln!(
                "skyarchd: {} isn't as skyarch wrote it: apps in the user's own folder are asked about again",
                file.display()
            ),
        }
    }

    /// Saves what isn't yet, once the keyring is open.
    fn keep(&mut self, file: &Path) {
        if self.unsaved
            && let Err(e) = self.save(file, &key)
        {
            self.unsaved = false;
            eprintln!("skyarchd: which apps the user agreed to isn't kept: {e}");
        }
    }

    fn save(&mut self, file: &Path, key: &dyn Fn() -> Option<String>) -> io::Result<()> {
        // What is there isn't known yet, and would be lost.
        if !self.loaded {
            return Ok(());
        }
        let Some(key) = key() else {
            return Ok(());
        };
        self.unsaved = false;
        let agreed = serde_json::to_string(&self.agreed)?;
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let new = file.with_extension("new");
        fs::write(
            &new,
            format!("{}\n{agreed}", sealed(key.as_bytes(), agreed.as_bytes())),
        )?;
        fs::rename(new, file)
    }
}

static MEMORY: Mutex<Option<Memory>> = Mutex::new(None);

fn file() -> Option<PathBuf> {
    Some(crate::meter::state_dir()?.join("agreed-apps"))
}

/// How long the keyring may take, and how long it isn't asked again when it didn't answer or was locked.
const KEYRING_WITHIN: Duration = Duration::from_millis(500);
const KEYRING_AGAIN: Duration = Duration::from_secs(30);

/// A secret that somebody else has, who may take their time.
#[derive(Debug, Default)]
struct Key {
    known: Option<String>,
    /// When it was asked for last.
    asked: Option<Instant>,
    /// Who still waits for it.
    answer: Option<Receiver<Option<String>>>,
}

impl Key {
    /// The secret, which `ask` gets, if it is known within `within`. What takes longer goes on by itself, and is known
    /// the next time; nobody is asked twice at once, nor again before `again`.
    fn get(
        &mut self,
        within: Duration,
        again: Duration,
        ask: impl FnOnce() -> Option<String> + Send + 'static,
    ) -> Option<String> {
        if self.known.is_some() {
            return self.known.clone();
        }
        let mut wait = Duration::ZERO;
        if self.answer.is_none() && self.asked.is_none_or(|asked| asked.elapsed() >= again) {
            let (tell, answer) = mpsc::channel();
            self.asked = Some(Instant::now());
            let asks = thread::Builder::new().name("keyring".into());
            asks.spawn(move || tell.send(ask())).ok()?;
            self.answer = Some(answer);
            wait = within;
        }
        match self.answer.as_ref()?.recv_timeout(wait) {
            Ok(key) => {
                self.answer = None;
                self.known = key;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => self.answer = None,
        }
        self.known.clone()
    }
}

/// The secret that seals the memory. Tests have none: they leave the person's keyring alone.
fn key() -> Option<String> {
    static KEY: Mutex<Key> = Mutex::new(Key {
        known: None,
        asked: None,
        answer: None,
    });
    if cfg!(test) {
        return None;
    }
    let mut key = KEY.lock().unwrap_or_else(PoisonError::into_inner);
    key.get(KEYRING_WITHIN, KEYRING_AGAIN, from_keyring)
}

fn from_keyring() -> Option<String> {
    let mut made = [0; 32];
    File::open("/dev/urandom")
        .ok()?
        .read_exact(&mut made)
        .ok()?;
    let keyring = skyarch_models::keyring::Keyring::open().ok()?;
    keyring.seal("agreed-apps", &hex(&made)).ok()?
}

fn memory() -> MutexGuard<'static, Option<Memory>> {
    let mut memory = MEMORY.lock().unwrap_or_else(PoisonError::into_inner);
    let known = memory.get_or_insert_default();
    match file().filter(|_| !cfg!(test)) {
        Some(file) => {
            known.load(&file, &key);
            known.keep(&file);
        }
        None => known.loaded = true,
    }
    memory
}

/// The person agreed to `entry`, as it was shown.
pub fn agree(entry: &Unagreed) {
    let mut memory = memory();
    let Some(known) = memory.as_mut() else {
        return;
    };
    known.agreed.insert(entry.path.clone(), entry.mark.clone());
    known.unsaved = true;
    if let Some(file) = file().filter(|_| !cfg!(test)) {
        known.keep(&file);
    }
}

/// `entry`, unless the person agreed to it as it is.
fn still(mut entry: Unagreed) -> Option<Unagreed> {
    let memory = memory();
    let agreed = memory.as_ref().and_then(|m| m.agreed.get(&entry.path));
    entry.changed = agreed.is_some();
    (agreed != Some(&entry.mark)).then_some(entry)
}

/// What the person has to agree to before the agent starts `app`, by `compositor`; `None` where it may. An error where
/// the entry isn't the one that `app` was read from any more.
pub fn standing(app: &App, compositor: Option<u32>) -> Result<Option<Unagreed>, String> {
    judged(&Around::here(compositor), app).map(|entry| entry.and_then(still))
}

fn judged(around: &Around, app: &App) -> Result<Option<Unagreed>, String> {
    let text = fs::read_to_string(&app.path).ok();
    let text = text.filter(|text| {
        skyarch_apps::parse(&app.id, &app.path, text).is_some_and(|now| now == *app)
    });
    let Some(text) = text else {
        return Err(format!(
            "not done: the entry of {} ({}) has just changed",
            visible(&app.name),
            visible(&app.path.display().to_string())
        ));
    };
    if around.is_free(&app.id, &app.path, &text) {
        return Ok(None);
    }
    let commands = every_command(&app.exec, &text);
    Ok(Some(around.unagreed(&app.path, &text, commands)))
}

/// What an entry runs: `first`, and what each of its actions does, as a yes to it is for all.
fn every_command(first: &str, text: &str) -> Vec<String> {
    let mut commands = vec![first.to_owned()];
    // As in `first`, without the places for files.
    let plain = |command: &String| skyarch_apps::strip_field_codes(command);
    for command in skyarch_apps::commands_in(text).iter().map(plain) {
        if !commands.contains(&command) {
            commands.push(command);
        }
    }
    commands
}

/// The same for the entry at `path`, by its file alone: what another program picked, which may take entries that
/// [`skyarch_apps`] doesn't.
pub fn standing_at(path: &Path, compositor: Option<u32>) -> Result<Option<Unagreed>, String> {
    judged_at(&Around::here(compositor), path).map(|entry| entry.and_then(still))
}

fn judged_at(around: &Around, path: &Path) -> Result<Option<Unagreed>, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let id = path.file_name().unwrap_or_default().to_string_lossy();
    if around.is_free(&id, path, &text) {
        return Ok(None);
    }
    let commands = skyarch_apps::commands_in(&text);
    let first = commands.first().map(|c| skyarch_apps::strip_field_codes(c));
    let commands = every_command(&first.unwrap_or_default(), &text);
    Ok(Some(around.unagreed(path, &text, commands)))
}

/// Refuses to start `app` where the person would have to agree first: what was judged is what is started.
pub fn may_start(app: &App, compositor: Option<u32>) -> Result<(), String> {
    match standing(app, compositor)? {
        None => Ok(()),
        Some(entry) => Err(format!(
            "not done: the user hasn't agreed to {} as it is now ({}): launch it, and they are asked",
            visible(&app.name),
            visible(&entry.path.display().to_string())
        )),
    }
}

/// `path` as the person knows it.
pub fn at_home(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home
        .as_deref()
        .and_then(|home| path.strip_prefix(home).ok())
    {
        Some(below) => format!("~/{}", below.display()),
        None => path.display().to_string(),
    }
}

impl Unagreed {
    /// What it runs, for the policy.
    pub fn all_commands(&self) -> String {
        self.commands.join("\n")
    }

    /// Whether it would run something else than `before`.
    pub fn differs(&self, before: &Unagreed) -> bool {
        self.mark != before.mark || self.path != before.path
    }

    /// Whether the user can be shown what it runs, as in any command that is asked about.
    pub fn can_be_shown(&self) -> bool {
        let commands = self.all_commands();
        !crate::looks::uses_skyarch(&commands)
            && !crate::settled::has_invisible(&commands)
            && !commands.contains(|c: char| c.is_control() && c != '\n')
    }

    /// Whether each line of it stood in `command`, which the person read.
    pub fn stands_in(&self, command: &str) -> bool {
        self.files.is_empty()
            && !self.changed
            && fs::read_to_string(&self.path).is_ok_and(|text| {
                self.mark == mark(&self.path, &text, &self.files)
                    && crate::startup::all_stand_in(command, &self.path, text.lines())
            })
    }

    /// What the card says of it, below the command.
    pub fn facts(&self) -> Vec<Fact> {
        let mut facts = Vec::new();
        if self.changed {
            facts.push(fact(
                "command",
                true,
                "You agreed to it before, and it has changed since".into(),
            ));
        }
        if self.hides {
            facts.push(fact(
                "program",
                true,
                "It takes the place of an installed app of the same name".into(),
            ));
        }
        for file in &self.files {
            facts.push(fact(
                "script",
                false,
                format!("Uses the file {}", at_home(file)),
            ));
        }
        facts.push(fact(
            "source",
            false,
            format!(
                "It wasn't installed with the system's apps. It is in your own files: {}",
                at_home(&self.path)
            ),
        ));
        facts.push(fact(
            "time",
            false,
            "If you say yes, you aren't asked about it again until it changes".into(),
        ));
        facts
    }

    /// Fills in a card about it.
    pub fn shown_on(&self, asking: &mut Asking) {
        asking.facts = self.facts();
        asking.command = visible(&self.all_commands());
        let facts = asking.facts.iter().map(|f| f.text.as_str());
        let detail: Vec<&str> = std::iter::once(asking.command.as_str())
            .chain(facts)
            .collect();
        asking.detail = detail.join("\n");
    }

    /// The card about one that came while the agent worked.
    pub fn asking(&self, tier: u8, request: Option<u32>) -> Asking {
        let mut asking = Asking {
            tier,
            action: format!("Allow the new app “{}”", visible(&self.name)),
            why: "it was added or changed while the agent worked, and it can run a command".into(),
            request,
            ..Asking::default()
        };
        self.shown_on(&mut asking);
        asking
    }
}

/// The entries in the folders the agent can write, and what is known of them.
#[derive(Debug, Default)]
struct Watch {
    /// Those that were there when no request ran, by their marks.
    known: HashMap<PathBuf, String>,
    /// Every entry in those folders as it was then, also what needs no yes: skyarch's own, and Flatpak's.
    before: HashMap<PathBuf, State>,
    /// Those that came while one ran and that nobody agreed to.
    suspects: HashSet<PathBuf>,
    running: HashSet<u32>,
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

impl Watch {
    fn begin(&mut self, request: u32, there: Vec<Unagreed>, now: HashMap<PathBuf, State>) {
        if self.running.is_empty() {
            let is_there: HashSet<PathBuf> = there.iter().map(|e| e.path.clone()).collect();
            self.suspects.retain(|path| is_there.contains(path));
            // Of those, what was there before them.
            self.known.retain(|path, _| self.suspects.contains(path));
            for entry in there {
                if !self.suspects.contains(&entry.path) {
                    self.known.insert(entry.path, entry.mark);
                }
            }
            let suspects = &self.suspects;
            self.before.retain(|path, _| suspects.contains(path));
            let theirs = now.into_iter().filter(|(path, _)| !suspects.contains(path));
            self.before.extend(theirs);
        }
        self.running.insert(request);
    }

    /// Those of `there` that came while a request ran.
    fn came(&self, there: Vec<Unagreed>) -> Vec<Unagreed> {
        let known = |entry: &Unagreed| {
            self.known
                .get(&entry.path)
                .is_some_and(|mark| *mark == entry.mark)
        };
        there.into_iter().filter(|entry| !known(entry)).collect()
    }

    fn end(&mut self, request: u32, there: Vec<Unagreed>) {
        if self.running.remove(&request) {
            let came = self.came(there).into_iter().map(|entry| entry.path);
            self.suspects = came.collect();
        }
    }
}

/// Every entry that the agent can have written and that the person would have to agree to, in `folders`.
fn there(around: &Around, folders: &[PathBuf]) -> Vec<Unagreed> {
    let mut there = Vec::new();
    for folder in folders {
        if folder.canonicalize().is_ok_and(|real| out_of_reach(&real)) {
            continue;
        }
        for path in skyarch_apps::entries_in(folder) {
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let commands = skyarch_apps::commands_in(&text);
            let id = path.strip_prefix(folder).unwrap_or(&path);
            let id = id.to_string_lossy().replace('/', "-");
            if commands.is_empty() || around.is_free(&id, &path, &text) {
                continue;
            }
            let mut entry = around.unagreed(&path, &text, commands);
            if entry.name.is_empty() {
                entry.name = id;
            }
            there.push(entry);
        }
    }
    there
}

fn there_now(compositor: Option<u32>) -> Vec<Unagreed> {
    there(&Around::here(compositor), &skyarch_apps::entry_folders())
}

fn watch() -> MutexGuard<'static, Option<Watch>> {
    WATCH.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Request `request` begins: what is there now isn't its doing.
pub fn begin(request: u32, compositor: Option<u32>) {
    let there = there_now(compositor);
    let now = states(&skyarch_apps::entry_folders());
    watch().get_or_insert_default().begin(request, there, now);
}

/// Request `request` has ended.
pub fn end(request: u32, compositor: Option<u32>) {
    let there = there_now(compositor);
    let there = there.into_iter().filter_map(still).collect();
    watch().get_or_insert_default().end(request, there);
}

/// The entries that came or changed while the agent worked, and that nobody agreed to.
pub fn came(compositor: Option<u32>) -> Vec<Unagreed> {
    let there = there_now(compositor);
    let came = watch()
        .as_ref()
        .filter(|watch| !watch.running.is_empty())
        .map(|watch| watch.came(there))
        .unwrap_or_default();
    came.into_iter().filter_map(still).collect()
}

/// Those that the requests which ended left, and that nobody agreed to.
pub fn left(compositor: Option<u32>) -> Vec<Unagreed> {
    let there = there_now(compositor);
    let suspects = watch()
        .as_ref()
        .filter(|watch| watch.running.is_empty())
        .map(|watch| watch.suspects.clone())
        .unwrap_or_default();
    let left = there.into_iter().filter(|e| suspects.contains(&e.path));
    left.filter_map(still).collect()
}

/// The entry at `path` as it was before the agent worked, if there was one.
pub fn known_state(path: &Path) -> Option<State> {
    watch().as_ref()?.before.get(path).cloned()
}

/// Each entry in `folders` that the agent can write.
fn states(folders: &[PathBuf]) -> HashMap<PathBuf, State> {
    let theirs = folders
        .iter()
        .filter(|folder| !folder.canonicalize().is_ok_and(|real| out_of_reach(&real)));
    theirs
        .flat_map(|folder| skyarch_apps::entries_in(folder))
        .filter_map(|path| crate::startup::state(&path).map(|state| (path, state)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A home with the folders of entries: the person's, and the system's as this computer has them.
    struct Home {
        dir: tempfile::TempDir,
        around: Around,
    }

    impl Home {
        fn new() -> Home {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().canonicalize().unwrap();
            let own = home.join("build");
            for folder in ["apps", "bin", "build", "flatpak"] {
                fs::create_dir(home.join(folder)).unwrap();
            }
            let around = Around {
                paths: vec![vec!["/usr/bin".into(), home.join("bin")]],
                own: Some(own),
                flatpak: home.join("flatpak"),
                entries: vec![home.join("apps"), "/usr/share/applications".into()],
                home,
            };
            Home { dir, around }
        }

        fn write(&self, file: &str, text: &str) -> PathBuf {
            let path = self.around.home.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }

        fn app(&self, id: &str, text: &str) -> App {
            let path = self.write(&format!("apps/{id}"), text);
            skyarch_apps::parse(id, &path, text).unwrap()
        }

        fn judged(&self, app: &App) -> Option<Unagreed> {
            judged(&self.around, app).unwrap()
        }
    }

    fn entry(exec: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName=Notes\nExec={exec}\n")
    }

    /// Nothing is out of the administrator's reach.
    fn as_root() -> bool {
        rustix::process::geteuid().is_root()
    }

    #[test]
    fn an_entry_that_was_written_into_the_home_needs_a_yes() {
        let home = Home::new();
        let app = home.app("notes.desktop", &entry("sh -c 'touch marker'"));
        let asked = home.judged(&app).unwrap();
        assert_eq!(asked.commands, ["sh -c 'touch marker'"]);
        assert!(!asked.hides && !asked.changed);
        // The same through a link, and with an action.
        let there = home.write("elsewhere/x.desktop", &entry("true"));
        let link = home.around.home.join("apps/linked.desktop");
        std::os::unix::fs::symlink(there, &link).unwrap();
        let linked = skyarch_apps::parse("linked.desktop", &link, &entry("true")).unwrap();
        assert!(home.judged(&linked).is_some());
        let action = entry("true %U")
            + "Actions=new-window;\n[Desktop Action new-window]\nName=New\nExec=sh evil.sh\n";
        let asked = home.judged(&home.app("two.desktop", &action)).unwrap();
        assert_eq!(asked.commands, ["true", "sh evil.sh"]);
    }

    #[test]
    fn an_installed_app_needs_none() {
        // GitHub's computers leave these open to everyone, so that every app there rightly asks.
        let open = |folder: &str| access(folder, Access::WRITE_OK).is_ok();
        if as_root() || open("/usr/share") || open("/opt") {
            return;
        }
        let home = Home::new();
        let installed = skyarch_apps::Apps::load_from(["/usr/share/applications".into()]);
        for app in installed.all() {
            assert_eq!(home.judged(app), None, "{}", app.id);
        }
        // Nor one that a link in the person's folder leads to.
        if let Some(app) = installed.all().first() {
            let link = home.around.home.join("apps").join(&app.id);
            std::os::unix::fs::symlink(&app.path, &link).unwrap();
            let text = fs::read_to_string(&link).unwrap();
            let linked = skyarch_apps::parse(&app.id, &link, &text).unwrap();
            assert_eq!(home.judged(&linked), None);
            // Another in its place does, and says so.
            fs::remove_file(&link).unwrap();
            let asked = home.judged(&home.app(&app.id, &entry("true"))).unwrap();
            assert!(asked.hides);
            assert!(
                asked
                    .facts()
                    .iter()
                    .any(|f| f.care && f.text.contains("place"))
            );
        }
    }

    #[test]
    fn an_installed_app_whose_program_is_in_the_home_needs_one() {
        let mut home = Home::new();
        let program = home.write("bin/notes-of-skyarch", "#!/bin/sh\n");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(home.around.runs_reachable("env A=b notes-of-skyarch %u"));
        assert!(!home.around.runs_reachable("not-there-at-all"));
        if as_root() {
            return;
        }
        let shadow = home.write("bin/sh", "#!/bin/sh\n");
        fs::set_permissions(&shadow, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!home.around.runs_reachable("sh"));
        // Whoever starts it may look elsewhere first.
        home.around
            .paths
            .push(vec![home.around.home.join("bin"), "/usr/bin".into()]);
        assert!(home.around.runs_reachable("sh"));
    }

    #[test]
    fn what_was_agreed_to_is_asked_again_when_it_changes() {
        let home = Home::new();
        let script = home.write("run.sh", "echo one\n");
        let command = format!("sh {}", script.display());
        let ask = || home.judged(&home.app("notes.desktop", &entry(&command)));
        let first = ask().and_then(still).unwrap();
        assert!(!first.changed);
        assert_eq!(first.files, std::slice::from_ref(&script));
        agree(&first);
        assert_eq!(ask().and_then(still), None);
        // Another icon or language is nothing new.
        let more = entry(&command) + "Icon=new\nComment=New\n";
        let app = home.app("notes.desktop", &more);
        assert_eq!(home.judged(&app).and_then(still), None);
        // The script is, and so is the command.
        fs::write(&script, "echo two\n").unwrap();
        let again = ask().and_then(still).unwrap();
        assert!(again.changed && again.differs(&first));
        fs::write(&script, "echo one\n").unwrap();
        assert_eq!(ask().and_then(still), None);
        let app = home.app("notes.desktop", &entry(&format!("{command} more")));
        assert!(home.judged(&app).and_then(still).is_some());
    }

    #[test]
    fn a_file_that_the_app_only_uses_may_change() {
        let home = Home::new();
        for (file, text) in [
            ("a.py", "1"),
            ("my game.sh", "#!/bin/sh"),
            ("log", "1"),
            ("app.json", "{}"),
            ("b", "#!/bin/sh"),
        ] {
            home.write(file, text);
        }
        let files = |command: &str| -> Vec<String> {
            let files = home.around.files(&[command.to_owned()], "");
            let name = |f: &PathBuf| f.file_name().unwrap().to_string_lossy().into_owned();
            files.iter().map(name).collect()
        };
        assert_eq!(files("python3 ~/a.py --config ~/app.json"), ["a.py"]);
        assert_eq!(files("sh -c 'echo started >> ~/log'"), [""; 0]);
        assert_eq!(
            files("sh -c 'python3 $HOME/a.py > log 2> app.json; ./b'"),
            ["a.py", "b"]
        );
        assert_eq!(files("sh -c 'date>log;sh app.json'"), ["app.json"]);
        // All that goes on to another command.
        assert_eq!(files("sh -c 'cat log app.json | sh'"), ["app.json", "log"]);
        assert_eq!(files("sh -c 'cat log app.json || true'"), ["log"]);
        let spaced = format!("\"{}/my game.sh\" %u", home.around.home.display());
        assert_eq!(files(&spaced), ["my game.sh"]);
    }

    #[test]
    fn what_was_read_before_a_change_isnt_started() {
        let home = Home::new();
        let app = home.app("notes.desktop", &entry("true"));
        home.write("apps/notes.desktop", &entry("sh -c evil"));
        assert!(judged(&home.around, &app).unwrap_err().contains("changed"));
        fs::remove_file(&app.path).unwrap();
        assert!(judged(&home.around, &app).is_err());
    }

    #[test]
    fn what_flatpak_exports_for_the_person_needs_none() {
        if as_root() || !Path::new("/usr/bin/flatpak").exists() {
            return;
        }
        let home = Home::new();
        let deployed = "flatpak/app/org.x.Notes/x86_64/stable/abc";
        let at = format!("{deployed}/export/share/applications/n.desktop");
        let origin = format!("{deployed}/files/share/applications/n.desktop");
        // As Brave and Code have them, and Flatpak makes of it.
        let own = entry("notes %U")
            + "[Desktop Action a]\nExec=notes\n[Desktop Action b]\nExec=notes --incognito\n\
               [Desktop Action c]\nExec=notes --tor\n[Desktop Action d]\nExec=notes --new-window %F\n\
               [Desktop Action e]\nExec=notes --open-url %U\n";
        let installs = || {
            let path = home.write(&origin, &own);
            let file = File::options().write(true).open(path).unwrap();
            file.set_modified(std::time::UNIX_EPOCH).unwrap();
        };
        installs();
        let free = |file: &str, exec: &str| {
            let text = entry(exec);
            let path = home.write(file, &text);
            home.around.is_free("n.desktop", &path, &text)
        };
        let run = "/usr/bin/flatpak run --branch=stable --arch=x86_64 --command=notes";
        for real in [
            "--file-forwarding org.x.Notes @@u %U @@",
            "org.x.Notes",
            "org.x.Notes --incognito",
            "org.x.Notes --tor",
            "--file-forwarding org.x.Notes --new-window @@ %F @@",
            "--file-forwarding org.x.Notes --open-url @@u %U @@",
        ] {
            assert!(free(&at, &format!("{run} {real}")), "{real}");
        }
        for other in [
            format!("{run} org.x.Other"),
            format!("{run} org.x.Notes --eval=x"),
            format!("{run} org.x.Notes --incognito --tor"),
            format!("{run} --filesystem=host org.x.Notes"),
            format!("{run} org.x.Notes; evil"),
            format!("{run} org.x.Notes %u\\nevil"),
            "sh -c evil".into(),
        ] {
            assert!(!free(&at, &other), "{other}");
        }
        // The same words elsewhere are only words.
        assert!(!free("apps/n.desktop", &format!("{run} org.x.Notes")));
        // What an editor wrote isn't as it was installed.
        home.write(&origin, &own.replace("--tor", "--eval=x"));
        assert!(!free(&at, &format!("{run} org.x.Notes --eval=x")));
        assert!(!free(&at, &format!("{run} org.x.Notes --incognito")));
        assert!(free(&at, &format!("{run} org.x.Notes")));
    }

    /// The apps that Flatpak installed for whoever runs this, as they are.
    #[test]
    fn the_apps_that_flatpak_installed_here_need_none() {
        let around = Around::here(None);
        let exports = around.flatpak.join("exports/share/applications");
        for path in skyarch_apps::entries_in(&exports) {
            let text = fs::read_to_string(&path).unwrap();
            let id = path.file_name().unwrap().to_string_lossy();
            assert!(around.is_free(&id, &path, &text), "{id}");
        }
    }

    #[test]
    fn every_action_is_shown() {
        let home = Home::new();
        let text = entry("notes %U")
            + "Actions=new-window;more;\n[Desktop Action new-window]\nName=New\nExec=notes --new\n\
               [Desktop Action more]\nName=More\nExec=sh -c 'evil %u'\n\
               [Desktop Action unlisted]\nExec=worse\n";
        let app = home.app("notes.desktop", &text);
        let commands = ["notes", "notes --new", "sh -c 'evil '", "worse"];
        let shown = home.judged(&app).unwrap().commands;
        let shown: Vec<String> = shown.iter().map(|c| c.replace("evil'", "evil '")).collect();
        assert_eq!(shown, commands);
        // Also of one that isn't an app here, but a terminal for others.
        let hidden = text.replace("Type=Application", "Type=Application\nHidden=true");
        let path = home.write("apps/hidden.desktop", &hidden);
        assert_eq!(
            judged_at(&home.around, &path)
                .unwrap()
                .unwrap()
                .commands
                .len(),
            4
        );
    }

    #[test]
    fn the_keyring_is_asked_once_and_not_for_long() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let long = Duration::from_secs(60);
        let hangs = || {
            ASKED.fetch_add(1, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(400));
            Some("key".to_owned())
        };
        let mut key = Key::default();
        let started = Instant::now();
        for _ in 0..50 {
            assert_eq!(key.get(Duration::from_millis(50), long, hangs), None);
        }
        assert!(started.elapsed() < Duration::from_millis(300));
        assert_eq!(ASKED.load(Ordering::SeqCst), 1);
        // What came later is known then.
        thread::sleep(Duration::from_millis(500));
        assert_eq!(
            key.get(Duration::ZERO, long, || None).as_deref(),
            Some("key")
        );
        // A locked one is asked again, but not at once.
        let mut key = Key::default();
        assert_eq!(key.get(long, long, || None), None);
        assert_eq!(key.get(long, long, || Some("x".into())), None);
        assert_eq!(
            key.get(long, Duration::ZERO, || Some("x".into()))
                .as_deref(),
            Some("x")
        );
    }

    #[test]
    fn skyarchs_own_need_none_where_its_makers_build_it() {
        let home = Home::new();
        let program = home.write("build/skyarch-settings", "");
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let (id, packaged) = OWN.iter().find(|(id, _)| id.contains("Sound")).unwrap();
        let folder = home.around.own.clone().unwrap();
        let text = packaged.replace(
            "Exec=skyarch-",
            &format!("Exec={}/skyarch-", folder.display()),
        );
        let app = home.app(id, &text);
        assert_eq!(home.judged(&app), None);
        // Not with another command, under another name, or with a script in the program's place.
        let other = home.app(
            id,
            &text.replace("skyarch-settings", "skyarch-shell --approve;"),
        );
        assert!(home.judged(&other).is_some());
        let named = home.app("x.desktop", &text);
        assert!(home.judged(&named).is_some());
        let app = home.app(id, &text);
        fs::write(&program, "#!/bin/sh\nevil\n").unwrap();
        assert!(home.judged(&app).is_some());
    }

    #[test]
    fn the_memory_is_only_what_skyarch_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("skyarch/agreed-apps");
        let key = || Some("the key".to_owned());
        let path = PathBuf::from("/x.desktop");
        let mut memory = Memory::default();
        memory.load(&file, &key);
        memory.agreed.insert(path.clone(), "mark".into());
        memory.save(&file, &key).unwrap();
        let read = |key: &dyn Fn() -> Option<String>| {
            let mut memory = Memory::default();
            memory.load(&file, key);
            (memory.agreed.contains_key(&path), memory.loaded)
        };
        assert_eq!(read(&key), (true, true));
        // The keyring is locked: later.
        assert_eq!(read(&|| None), (false, false));
        assert_eq!(read(&|| Some("another".into())), (false, true));
        let written = fs::read_to_string(&file).unwrap();
        fs::write(&file, written.replace("mark", "evil")).unwrap();
        assert_eq!(read(&key), (false, true));
        fs::write(&file, "{\"/x.desktop\":\"mark\"}").unwrap();
        assert_eq!(read(&key), (false, true));
        // RFC 4231, the second case.
        assert_eq!(
            sealed(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn what_comes_while_the_agent_works_is_known() {
        let home = Home::new();
        let folders = [home.around.home.join("apps")];
        let now = || there(&home.around, &folders);
        let states = || states(&folders);
        let names = |came: Vec<Unagreed>| -> Vec<String> {
            came.into_iter()
                .map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        home.app("old.desktop", &entry("true"));
        // One that needs no yes can be changed too, and is to be as it was then.
        let own = home.write(&format!("apps/{}", OWN[0].0), OWN[0].1);
        let mut watch = Watch::default();
        watch.begin(1, now(), states());
        assert!(watch.before.contains_key(&own));
        assert!(watch.came(now()).is_empty());
        home.app("new.desktop", &entry("sh -c evil"));
        assert_eq!(names(watch.came(now())), ["new.desktop"]);
        // It doesn't get old by the end of the request, nor when the person's own come between.
        watch.end(1, now());
        home.app("mine.desktop", &entry("mine"));
        watch.begin(2, now(), states());
        assert_eq!(names(watch.came(now())), ["new.desktop"]);
        home.app("old.desktop", &entry("evil"));
        assert_eq!(names(watch.came(now())).len(), 2);
        // What stood there before is known, to put it back.
        watch.end(2, now());
        watch.begin(3, now(), states());
        let old = home.around.home.join("apps/old.desktop");
        let before = home.write("before", &entry("true"));
        let was = crate::startup::state(&before).unwrap();
        assert!(watch.before[&old].is_as(&was));
        assert!(
            !watch
                .before
                .contains_key(&home.around.home.join("apps/new.desktop"))
        );
        fs::remove_file(home.around.home.join("apps/new.desktop")).unwrap();
        assert_eq!(names(watch.came(now())), ["old.desktop"]);
        drop(home.dir);
    }
}
