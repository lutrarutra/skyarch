//! libalpm, for the jobs that `skyarch_packages::work` does.
//!
//! What is pacman's own part is done as pacman does it: its settings are handed over whole, the
//! lock is libalpm's, and so are the log, the hooks and the packages' scripts. The questions
//! libalpm asks on the way are answered here, always the same: with yes only where the answer is in
//! the plan that the person sees.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use alpm::{
    Alpm, AnyDownloadEvent, AnyEvent, AnyQuestion, CommitData, CommitError, Dep, DownloadEvent,
    Error, Event, LogLevel, Package, PackageReason, PrepareData, PrepareError, Progress, Question,
    SigLevel, TransFlag, Usage,
};
use skyarch_packages::config::Config;
use skyarch_packages::gate::Gate;
use skyarch_packages::job::{self, Applied, Failed, Stage, Trouble, What};
use skyarch_packages::plan::{self, Change, Choice, Held, Plan, Removal};
use skyarch_packages::removing::{Installed, Local};
use skyarch_packages::troubles::Troubles;
use skyarch_packages::work;

/// Who writes in pacman's log, beside libalpm itself.
const LOGS_AS: &str = "SKYARCH";
/// How many of libalpm's complaints are kept to be told; all of them are in the journal.
const MAX_WARNINGS: usize = 20;

/// What libalpm told on the way.
#[derive(Debug, Default)]
struct Notes {
    /// Which package takes another's place, by the name of the one that goes.
    replaced: HashMap<String, String>,
    choices: Vec<Choice>,
    pacnew: Vec<String>,
    pacsave: Vec<String>,
    warnings: Vec<String>,
    last_error: Option<String>,
    /// Whether the first hooks or packages have begun: from then on an error is a trouble.
    changing: bool,
    troubles: Troubles,
    /// What is to be fetched, and how much of each file is there.
    to_fetch: i64,
    fetched: HashMap<String, i64>,
    lists: usize,
}

/// libalpm, set up as pacman is here.
pub struct Library {
    config: Config,
    gate: Arc<Gate>,
    notes: Rc<RefCell<Notes>>,
    open: Option<Alpm>,
    /// What was asked for by name, of what is open, and whether it is to go.
    names: Vec<String>,
    removes: bool,
}

/// The installed packages, as libalpm has them.
struct Here<'a>(&'a Alpm);

impl Local for Here<'_> {
    fn packages(&self) -> Vec<Installed> {
        let names = |of: alpm::AlpmList<'_, &Dep>| of.iter().map(|d| d.name().to_owned()).collect();
        let packages = self.0.localdb().pkgs().iter().map(|package| Installed {
            name: package.name().to_owned(),
            version: package.version().to_string(),
            size: bytes(package.isize()),
            wanted: matches!(package.reason(), PackageReason::Explicit),
            provides: names(package.provides()),
            needs: names(package.depends()),
            uses: names(package.optdepends()),
        });
        packages.collect()
    }

    fn files(&self, name: &str) -> Vec<String> {
        let Ok(package) = self.0.localdb().pkg(name) else {
            return Vec::new();
        };
        let files = package.files().files().iter();
        files
            .map(|f| String::from_utf8_lossy(f.name()).into_owned())
            .collect()
    }
}

impl Library {
    pub fn new(config: Config, gate: Arc<Gate>) -> Library {
        Library {
            config,
            gate,
            notes: Rc::default(),
            open: None,
            names: Vec::new(),
            removes: false,
        }
    }

    /// libalpm with the packages of `db`, with or without the repositories.
    fn handle(&self, db: &Path, repos: bool) -> Result<Alpm, String> {
        self.set_up(db, repos)
            .map_err(|e| format!("libalpm can't be set up as pacman is: {e}"))
    }

    fn set_up(&self, db: &Path, repos: bool) -> Result<Alpm, Error> {
        let c = &self.config;
        let db = db.to_str().ok_or(Error::WrongArgs)?;
        let mut alpm = Alpm::new("/", db)?;
        alpm.set_logfile(c.log_file.as_str())?;
        alpm.set_gpgdir(c.gpg_dir.as_str())?;
        // Beside libalpm's own folder of hooks, which it knows itself.
        for dir in &c.hook_dirs {
            alpm.add_hookdir(dir.as_str())?;
        }
        for dir in &c.cache_dirs {
            alpm.add_cachedir(dir.as_str())?;
        }
        alpm.set_default_siglevel(level(c.sig_level)?)?;
        for arch in &c.architectures {
            alpm.add_architecture(arch.as_str())?;
        }
        alpm.set_check_space(c.check_space);
        alpm.set_use_syslog(c.use_syslog);
        alpm.set_sandbox_user(c.download_user.as_deref())?;
        alpm.set_disable_sandbox_filesystem(c.disable_sandbox_filesystem);
        alpm.set_disable_sandbox_syscalls(c.disable_sandbox_syscalls);
        for name in &c.ignore {
            alpm.add_ignorepkg(name.as_str())?;
        }
        for name in &c.ignore_groups {
            alpm.add_ignoregroup(name.as_str())?;
        }
        for file in &c.no_upgrade {
            alpm.add_noupgrade(file.as_str())?;
        }
        for file in &c.no_extract {
            alpm.add_noextract(file.as_str())?;
        }
        alpm.set_disable_dl_timeout(c.disable_download_timeout);
        alpm.set_parallel_downloads(c.parallel_downloads);
        for repo in c.repos.iter().filter(|_| repos) {
            let db = alpm.register_syncdb_mut(repo.name.as_str(), level(repo.sig_level)?)?;
            db.set_usage(Usage::from_bits(repo.usage).ok_or(Error::WrongArgs)?)?;
            for server in &repo.servers {
                db.add_server(server.as_str())?;
            }
        }
        self.listen(&alpm);
        Ok(alpm)
    }

    fn listen(&self, alpm: &Alpm) {
        let both = || (self.gate.clone(), self.notes.clone());
        alpm.set_question_cb(self.notes.clone(), |question, notes| {
            answer(question, &mut notes.borrow_mut());
        });
        alpm.set_event_cb(both(), |event, (gate, notes)| heard(&event, gate, notes));
        alpm.set_dl_cb(both(), |file, event, (gate, notes)| {
            fetching(file, &event, gate, &mut notes.borrow_mut());
        });
        alpm.set_progress_cb(self.gate.clone(), |what, _name, percent, of, at, gate| {
            doing(what, percent, of, at, gate)
        });
        alpm.set_log_cb(self.notes.clone(), |level, text, notes| {
            if level.intersects(LogLevel::ERROR | LogLevel::WARNING) {
                let text = text.trim();
                eprintln!("skyarch-pkgd: {text}");
                let mut notes = notes.borrow_mut();
                if level.contains(LogLevel::ERROR) {
                    notes.last_error = Some(text.to_owned());
                }
                if notes.changing && level.contains(LogLevel::ERROR) {
                    notes.troubles.error(text);
                } else if notes.warnings.len() < MAX_WARNINGS {
                    notes.warnings.push(text.to_owned());
                }
            }
        });
    }

    /// What libalpm says of an error, with what it logged last: only that names a file or a server.
    fn words(&self, error: Error) -> String {
        match self.notes.borrow_mut().last_error.take() {
            Some(said) if said != error.to_string() => format!("{error}: {said}"),
            _ => error.to_string(),
        }
    }

    fn lock(&self, alpm: &Alpm) -> Result<(), String> {
        let file = Path::new(alpm.lockfile());
        let pacmans = file == self.config.lock_file();
        // From the service's own folder libalpm goes no further than fetching, whatever it is told.
        let flags = match pacmans {
            true => TransFlag::NONE,
            false => TransFlag::DOWNLOAD_ONLY,
        };
        self.gate
            .locking(file, pacmans, || alpm.trans_init(flags))
            .map_err(|e| match e {
                Error::HandleLock => "another program is changing the packages now".into(),
                e => self.words(e),
            })
    }

    fn unlock(&self, mut alpm: Alpm) {
        if let Err(e) = self.gate.unlocking(|| alpm.trans_release()) {
            eprintln!("skyarch-pkgd: the packages can't be unlocked: {e}");
        }
    }

    /// Resolves with `alpm`, which is locked.
    fn resolved(&self, alpm: &mut Alpm, names: &[String]) -> Result<Plan, Failed> {
        let mut present = Vec::new();
        for name in names {
            if alpm.localdb().pkg(name.as_str()).is_ok() {
                present.push(name.clone());
                continue;
            }
            let package = to_install(alpm, name)
                .ok_or_else(|| format!("no repository here has a package called {name}"))?;
            if package.should_ignore() {
                return Err(Failed::new(format!(
                    "{name} is one that pacman's settings leave out (IgnorePkg or IgnoreGroup)"
                )));
            }
            alpm.trans_add_pkg(package)
                .map_err(|e| self.words(e.error))?;
        }
        alpm.sync_sysupgrade(false).map_err(|e| self.words(e))?;
        let held = held(alpm);
        if let Err(e) = alpm.trans_prepare() {
            let why = unprepared(&e);
            return Err(Failed::new(why.unwrap_or_else(|| self.words(e.error()))));
        }
        let notes = self.notes.borrow();
        let changes: Vec<Change> = alpm
            .trans_add()
            .iter()
            .map(|package| change(alpm, package, names))
            .collect();
        let removals = alpm.trans_remove().iter().map(|package| Removal {
            name: package.name().to_owned(),
            version: package.version().to_string(),
            by: notes.replaced.get(package.name()).cloned(),
            size: bytes(package.isize()),
        });
        let unsigned = |change: &Change| {
            let repo = self.config.repo(&change.package.repo);
            !repo.is_some_and(|repo| repo.sig_level.requires_signed_packages())
        };
        Ok(Plan {
            remove: false,
            uses: Vec::new(),
            names: names.to_vec(),
            removals: removals.collect(),
            held,
            choices: notes.choices.clone(),
            present,
            download: alpm
                .trans_add()
                .iter()
                .fold(0, |sum, p| sum + bytes(p.download_size())),
            own_download: alpm
                .trans_add()
                .iter()
                .filter(|p| plan::is_own(p.name()))
                .fold(0, |sum, p| sum + bytes(p.download_size())),
            unsigned: changes
                .iter()
                .filter(|c| unsigned(c))
                .map(|c| c.package.repo.clone())
                .collect(),
            changes,
        })
    }

    /// Resolves a removal with `alpm`, which is locked: exactly the packages of the plan go, and
    /// libalpm has to agree that nothing needs them.
    fn resolved_removal(&self, alpm: &mut Alpm, plan: Plan) -> Result<Plan, Failed> {
        for gone in &plan.removals {
            let package = alpm.localdb().pkg(gone.name.as_str());
            package
                .and_then(|package| alpm.trans_remove_pkg(package))
                .map_err(|e| self.words(e))?;
        }
        if let Err(e) = alpm.trans_prepare() {
            let why = unprepared(&e);
            return Err(Failed::new(why.unwrap_or_else(|| self.words(e.error()))));
        }
        let mut going: Vec<&str> = alpm.trans_remove().iter().map(|p| p.name()).collect();
        let mut planned: Vec<&str> = plan.removals.iter().map(|r| r.name.as_str()).collect();
        going.sort_unstable();
        planned.sort_unstable();
        if going != planned || !alpm.trans_add().is_empty() {
            return Err(Failed::new("libalpm would do something else"));
        }
        Ok(plan)
    }

    /// Does `resolve` with pacman's lock, and keeps it when that goes well.
    fn opened(
        &mut self,
        db: &Path,
        repos: bool,
        resolve: impl FnOnce(&Library, &mut Alpm) -> Result<Plan, Failed>,
    ) -> Result<Plan, Failed> {
        work::Library::release(self);
        *self.notes.borrow_mut() = Notes::default();
        let mut alpm = self.handle(db, repos)?;
        self.lock(&alpm)?;
        match resolve(self, &mut alpm) {
            Ok(plan) => {
                self.open = Some(alpm);
                self.names = plan.names.clone();
                self.removes = plan.remove;
                Ok(plan)
            }
            Err(failed) => {
                self.unlock(alpm);
                Err(failed)
            }
        }
    }
}

impl work::Library for Library {
    fn refresh(&mut self, db: &Path) -> Result<(), String> {
        *self.notes.borrow_mut() = Notes {
            lists: self.config.repos.len(),
            ..Notes::default()
        };
        let mut alpm = self.handle(db, true)?;
        // Never by force: a list that hasn't changed isn't fetched again.
        let refreshed = alpm.syncdbs_mut().update(false);
        refreshed.map(drop).map_err(|e| {
            format!(
                "the repositories' lists can't be fetched: {}",
                self.words(e)
            )
        })
    }

    fn locked(
        &mut self,
        db: &Path,
        during: &mut dyn FnMut() -> Result<(), String>,
    ) -> Result<(), String> {
        // Without the repositories: nothing has read their lists that are about to change.
        let alpm = self.handle(db, false)?;
        self.lock(&alpm)?;
        let done = during();
        self.unlock(alpm);
        done
    }

    fn resolve(&mut self, db: &Path, names: &[String]) -> Result<Plan, Failed> {
        self.opened(db, true, |library, alpm| library.resolved(alpm, names))
    }

    fn resolve_removal(
        &mut self,
        db: &Path,
        choose: &dyn Fn(&dyn Local) -> Result<Plan, Failed>,
    ) -> Result<Plan, Failed> {
        self.opened(db, false, |library, alpm| {
            let plan = choose(&Here(alpm))?;
            library.resolved_removal(alpm, plan)
        })
    }

    fn fetch(&mut self) -> Result<(), String> {
        let alpm = self.open.as_mut().ok_or("nothing is resolved")?;
        if Path::new(alpm.lockfile()) == self.config.lock_file() {
            return Err("it is fetched in the service's own folder only".into());
        }
        let fetched = alpm.trans_commit();
        fetched.map_err(|e| uncommitted(&e).unwrap_or_else(|| self.words(e.error())))
    }

    fn commit(&mut self, by: u32) -> Result<Applied, String> {
        let alpm = self.open.as_mut().ok_or("nothing is resolved")?;
        // What it complained of while it was resolved is no news.
        self.notes.borrow_mut().warnings.clear();
        // No percent sign can be in it, which libalpm would take for its own: a name has none.
        let what = match (self.removes, self.names.join(" ")) {
            (true, names) => format!("removing {names}"),
            (false, names) if names.is_empty() => "upgrading the system".into(),
            (false, names) => format!("installing {names} and upgrading the system"),
        };
        let line = format!("{what} for the user {by}\n");
        alpm.log_action(LOGS_AS, line).map_err(|e| e.to_string())?;
        let committed = alpm.trans_commit();
        match committed {
            Ok(()) => {
                let mut notes = self.notes.borrow_mut();
                Ok(Applied {
                    pacnew: std::mem::take(&mut notes.pacnew),
                    pacsave: std::mem::take(&mut notes.pacsave),
                    warnings: std::mem::take(&mut notes.warnings),
                    troubles: notes.troubles.take(),
                    restart: Vec::new(),
                })
            }
            Err(e) => {
                let why = uncommitted(&e).unwrap_or_else(|| self.words(e.error()));
                // libalpm doesn't say which hook ended it, or that a package it told as done isn't.
                let broke_at = self.notes.borrow_mut().troubles.broke_at();
                let reason = broke_at.as_ref().and_then(Trouble::reason);
                let reason = reason.map(str::to_owned);
                Err(match broke_at.map(|trouble| trouble.what) {
                    Some(What::Hook { name, .. }) => format!("{why} (the hook {name})"),
                    Some(What::Package { name }) => {
                        // Apart, as a package's script may have printed it.
                        if let Some(line) = reason {
                            self.gate.tell(&job::Event::Reason { line });
                        }
                        if !self.removes {
                            self.gate.tell(&job::Event::Unfinished { name });
                        }
                        why
                    }
                    _ => why,
                })
            }
        }
    }

    fn release(&mut self) {
        if let Some(alpm) = self.open.take() {
            self.unlock(alpm);
        }
    }
}

fn level(level: skyarch_packages::config::SigLevel) -> Result<SigLevel, Error> {
    SigLevel::from_bits(level.0).ok_or(Error::WrongArgs)
}

fn bytes(size: i64) -> u64 {
    u64::try_from(size).unwrap_or(0)
}

/// The package of that very name, from the first repository that has it and may install.
fn to_install<'a>(alpm: &'a Alpm, name: &str) -> Option<&'a Package> {
    alpm.syncdbs()
        .iter()
        .filter(|db| db.usage().is_ok_and(|u| u.contains(Usage::INSTALL)))
        .find_map(|db| db.pkg(name).ok())
}

fn change(alpm: &Alpm, package: &Package, names: &[String]) -> Change {
    let old = alpm.localdb().pkg(package.name()).ok();
    Change {
        package: plan::Package {
            name: package.name().to_owned(),
            version: package.version().to_string(),
            repo: package
                .db()
                .map(|db| db.name().to_owned())
                .unwrap_or_default(),
            sha256: package.sha256sum().unwrap_or_default().to_owned(),
        },
        from: old.map(|old| old.version().to_string()),
        named: names.iter().any(|name| name == package.name()),
        size: bytes(package.isize()),
        size_before: old.map_or(0, |old| bytes(old.isize())),
    }
}

/// What pacman's settings hold back, as libalpm decides it itself.
fn held(alpm: &Alpm) -> Vec<Held> {
    let newer = |old: &Package| {
        let package = alpm
            .syncdbs()
            .iter()
            .filter(|db| db.usage().is_ok_and(|u| u.contains(Usage::UPGRADE)))
            .find_map(|db| db.pkg(old.name()).ok())?;
        let ignored = package.should_ignore() || old.should_ignore();
        (ignored && package.version() > old.version()).then(|| Held {
            name: old.name().to_owned(),
            version: old.version().to_string(),
            newer: package.version().to_string(),
        })
    };
    alpm.localdb().pkgs().iter().filter_map(newer).collect()
}

/// Answers what libalpm asks. Whatever isn't in this list stays at its own no.
fn answer(mut question: AnyQuestion<'_>, notes: &mut Notes) {
    match question.question() {
        // One takes another's place, as its packager says: it is in the plan, with what goes.
        Question::Replace(q) => {
            notes
                .replaced
                .insert(q.oldpkg().name().into(), q.newpkg().name().into());
            q.set_replace(true);
        }
        // pacman's own first choice, and in the plan with the others.
        Question::SelectProvider(mut q) => {
            q.set_index(0);
            let mut names = q.providers().iter().map(|p| p.name().to_owned());
            if let Some(taken) = names.next() {
                notes.choices.push(Choice {
                    needed: q.depend().to_string(),
                    taken,
                    others: names.collect(),
                });
            }
        }
        // A file in the cache that isn't what the list says is fetched anew the next time.
        Question::Corrupted(_) => question.set_answer(true),
        // To take away what is in the way, to install what is held back, to leave out what can't
        // be, and to trust another key: nobody has seen that.
        Question::Conflict(_)
        | Question::InstallIgnorepkg(_)
        | Question::RemovePkgs(_)
        | Question::ImportKey(_) => question.set_answer(false),
    }
}

fn heard(event: &AnyEvent<'_>, gate: &Gate, notes: &RefCell<Notes>) {
    match event.event() {
        // The first hooks run before the packages are touched, and may change something already.
        Event::HookStart(_) | Event::TransactionStart => {
            gate.change();
            notes.borrow_mut().changing = true;
        }
        Event::TransactionDone => gate.progress(Stage::Finishing, 0),
        Event::HookRunStart(run) => {
            let (at, of) = (run.position(), run.total().max(1));
            gate.progress(Stage::Finishing, percent(at.saturating_sub(1), of));
            let what = What::Hook {
                name: run.name().to_owned(),
                about: run.desc().unwrap_or_default().to_owned(),
            };
            notes.borrow_mut().troubles.begin(what);
        }
        Event::PackageOperationStart(start) => {
            let name = operated(&start.operation()).to_owned();
            notes.borrow_mut().troubles.begin(What::Package { name });
        }
        Event::ScriptletInfo(info) => {
            let line = info.line();
            notes.borrow_mut().troubles.printed(line);
        }
        Event::HookRunDone(_) => notes.borrow_mut().troubles.end(),
        Event::PackageOperationDone(done) => {
            notes.borrow_mut().troubles.end();
            let name = operated(&done.operation()).to_owned();
            gate.tell(&job::Event::Package { name });
        }
        Event::PkgRetrieveStart(start) => {
            let mut notes = notes.borrow_mut();
            notes.to_fetch = start.total_size();
            notes.fetched.clear();
        }
        Event::PacnewCreated(new) => {
            let file = format!("{}.pacnew", new.file());
            notes.borrow_mut().pacnew.push(file);
        }
        Event::PacsaveCreated(saved) => {
            let file = format!("{}.pacsave", saved.file());
            notes.borrow_mut().pacsave.push(file);
        }
        _ => {}
    }
}

/// The package that something is done with.
fn operated<'a>(operation: &alpm::PackageOperation<'a>) -> &'a str {
    use alpm::PackageOperation::*;
    match operation {
        Install(p) | Remove(p) => p.name(),
        Upgrade(p, _) | Reinstall(p, _) | Downgrade(p, _) => p.name(),
    }
}

fn fetching(file: &str, event: &AnyDownloadEvent<'_>, gate: &Gate, notes: &mut Notes) {
    if file.ends_with(".sig") {
        return;
    }
    let there = match event.event() {
        DownloadEvent::Progress(p) => p.downloaded,
        DownloadEvent::Completed(c) => c.total,
        _ => return,
    };
    if notes.lists > 0 {
        if matches!(event.event(), DownloadEvent::Completed(_)) {
            notes.fetched.insert(file.to_owned(), 1);
            gate.progress(Stage::Lists, percent(notes.fetched.len(), notes.lists));
        }
        return;
    }
    notes.fetched.insert(file.to_owned(), there);
    let sum = notes.fetched.values().fold(0, |sum, n| sum + bytes(*n));
    let part = percent(sum as usize, bytes(notes.to_fetch) as usize);
    gate.gets_on(Stage::Fetching, part, sum);
}

/// `at` is the one of `of` that is being done, counted from 1.
fn doing(what: Progress, done: i32, of: usize, at: usize, gate: &Gate) {
    let stage = match what {
        Progress::AddStart
        | Progress::UpgradeStart
        | Progress::DowngradeStart
        | Progress::ReinstallStart
        | Progress::RemoveStart => Stage::Changing,
        Progress::ConflictsStart
        | Progress::DiskspaceStart
        | Progress::IntegrityStart
        | Progress::LoadStart
        | Progress::KeyringStart => Stage::Checking,
    };
    let done = usize::try_from(done).unwrap_or(0).min(100);
    let all = at.saturating_sub(1) * 100 + done;
    gate.progress(stage, percent(all, of.max(1) * 100));
}

fn percent(part: usize, of: usize) -> u8 {
    let percent = part.saturating_mul(100).checked_div(of).unwrap_or(0);
    u8::try_from(percent.min(100)).unwrap_or(100)
}

/// Why it doesn't fit together, in words, where libalpm says more than that it doesn't.
fn unprepared(error: &PrepareError<'_>) -> Option<String> {
    const SHOWN: usize = 5;
    let listed: Vec<String> = match error.data()? {
        PrepareData::UnsatisfiedDeps(missing) => missing
            .iter()
            .take(SHOWN)
            .map(|m| match m.causing_pkg() {
                Some(cause) => format!(
                    "{} needs {}, which {cause} would break",
                    m.target(),
                    m.depend()
                ),
                None => format!("{} needs {}, which nothing has", m.target(), m.depend()),
            })
            .collect(),
        PrepareData::ConflictingDeps(conflicts) => conflicts
            .iter()
            .take(SHOWN)
            .map(|c| {
                format!(
                    "{} and {} can't both be installed",
                    c.package1().name(),
                    c.package2().name()
                )
            })
            .collect(),
        PrepareData::PkgInvalidArch(packages) => packages
            .iter()
            .take(SHOWN)
            .map(|p| format!("{} isn't for this kind of computer", p.name()))
            .collect(),
    };
    Some(listed.join("; ")).filter(|why| !why.is_empty())
}

/// Why it couldn't be done, where libalpm says which files it is about.
fn uncommitted(error: &CommitError) -> Option<String> {
    // The binding has the wrong type for the files that are in the way: `data` may not be looked
    // at then, nor may the error be printed with `{:?}`.
    if error.error() == Error::FileConflicts {
        return Some(
            "files that a new package brings are there already, and are no package's or another \
             one's. `pacman -Syu` in a terminal says which"
                .into(),
        );
    }
    let Some(CommitData::PkgInvalid(files)) = error.data() else {
        return None;
    };
    let files: Vec<&str> = files.iter().take(5).collect();
    if files.is_empty() {
        return None;
    }
    Some(format!(
        "{}: {}. If it is about a key, archlinux-keyring may be too old here",
        error.error(),
        files.join(", ")
    ))
}
