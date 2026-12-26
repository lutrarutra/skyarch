//! Does one job with Flatpak's library for the agent's daemon, and ends (see
//! `skyarch_software::job`): fetches Flathub's catalogue, finds out what an app comes to, installs
//! or removes one for this user, or updates those they have.
//!
//! The daemon asks the person first. What they approved comes with the job, and is compared with
//! what Flatpak is about to do, before anything is fetched or removed.
//!
//! Two installations are used. The person's own is Flatpak's usual one, which nothing but an
//! approved job changes. skyarch's own, in its cache, never holds an app: it is where Flathub's
//! catalogue is fetched to, and what an app comes to is found out, while Flathub isn't set up for
//! the person.

use std::cell::{Cell, RefCell};
use std::env::consts::ARCH;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use libflatpak::gio::{Cancellable, File};
use libflatpak::glib::{Bytes, Error, GStr, KeyFile, KeyFileFlags};
use libflatpak::prelude::*;
use libflatpak::{
    Installation, InstalledRef, Instance, RefKind, Remote, Transaction, TransactionErrorDetails,
    TransactionOperationType,
};
use skyarch_software::adding::Adding;
use skyarch_software::installed::delete_data;
use skyarch_software::job::{
    Data, Done, Event, Failed, Installed, Job, Newer, Plan, Progress, Telling, Updates, reference,
};
use skyarch_software::metadata::{Metadata, Value};
use skyarch_software::permissions::permissions;
use skyarch_software::{Elsewhere, FLATHUB, Places, is_app_id, is_flathub_address};

/// Flathub as it describes itself, with the key its commits are signed with
/// (<https://dl.flathub.org/repo/flathub.flatpakrepo>, December 2026).
const FLATHUB_REPO: &[u8] = include_bytes!("../data/flathub.flatpakrepo");
/// How long Flatpak may take to end once the job is stopped.
const TO_STOP: Duration = Duration::from_secs(30);
/// How often it tells how far it is, in milliseconds.
const EVERY: u32 = 500;

fn main() -> ExitCode {
    let mut line = String::new();
    // The rest of the input stays unread: its end is the sign to stop.
    let read = io::stdin().lock().read_line(&mut line);
    let job: Job = match read.map(|_| serde_json::from_str(&line)) {
        Ok(Ok(job)) => job,
        _ => {
            eprintln!("skyarch-flatpak does jobs for skyarchd, and has none");
            return ExitCode::FAILURE;
        }
    };
    let stop = Cancellable::new();
    let on_end = stop.clone();
    thread::spawn(move || {
        let _ = io::stdin().lock().read_to_end(&mut Vec::new());
        on_end.cancel();
        thread::sleep(TO_STOP);
        std::process::exit(1);
    });
    let event = match done(&job, &stop) {
        Ok(done) => Event::Done(done),
        Err(why) => Event::Failed(why),
    };
    tell(&event);
    match event {
        Event::Failed(_) => ExitCode::FAILURE,
        _ => ExitCode::SUCCESS,
    }
}

/// Tells the daemon; whether it still listens, its closed input says.
fn tell(event: &Event) {
    if let Ok(line) = serde_json::to_string(event) {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{line}").and_then(|()| out.flush());
    }
}

fn done(job: &Job, stop: &Cancellable) -> Result<Done, Failed> {
    tidy(stop);
    match job {
        Job::Tidy => Ok(Done::Nothing),
        Job::Refresh => refresh(stop).map(|()| Done::Nothing),
        Job::Plan { id, branch } => plan(id, branch, stop).map(Done::Plan),
        Job::Install { plan } => install(plan, stop).map(|()| Done::Nothing),
        Job::Look { id, data } => look(id, *data, stop).map(Done::Look),
        Job::Remove { installed, data } => remove(installed, *data, stop).map(|()| Done::Nothing),
        Job::Updates => updates(stop).map(Done::Updates),
        Job::Update { updates } => update(updates, stop).map(|()| Done::Nothing),
    }
}

fn failed(what: &str) -> impl FnOnce(Error) -> Failed {
    move |e| Failed::new(format!("{what}: {}", e.message().trim()))
}

fn the_users(stop: &Cancellable) -> Result<Installation, Failed> {
    let users = Installation::new_user(Some(stop)).map_err(failed("Flatpak can't be used"))?;
    users.set_no_interaction(true);
    Ok(users)
}

/// skyarch's own, with Flathub set up in it.
fn our_own(stop: &Cancellable) -> Result<Installation, Failed> {
    let dir = Places::here()
        .own
        .ok_or_else(|| Failed::new("there is no home directory"))?;
    fs::create_dir_all(&dir)
        .map_err(|e| Failed::new(format!("{} can't be made: {e}", dir.display())))?;
    let ours = Installation::for_path(&File::for_path(&dir), true, Some(stop))
        .map_err(failed("Flatpak can't be used"))?;
    ours.set_no_interaction(true);
    if !has_flathub(&ours, stop)? {
        add_flathub(&ours, stop).map_err(failed("Flathub can't be set up"))?;
    }
    Ok(ours)
}

/// Whether Flathub is set up there. A source that is only called so is an error: nothing is
/// installed from it.
fn has_flathub(installation: &Installation, stop: &Cancellable) -> Result<bool, Failed> {
    let Ok(remote) = installation.remote_by_name(FLATHUB, Some(stop)) else {
        return Ok(false);
    };
    let url = remote.url().unwrap_or_default();
    if !is_flathub_address(&url) {
        return Err(Failed::new(format!(
            "the source called {FLATHUB} here isn't Flathub: its address is {url}"
        )));
    }
    if !remote.is_gpg_verify() {
        return Err(Failed::new(
            "Flathub is set up here without checking its signatures",
        ));
    }
    if remote.is_disabled() {
        return Err(Failed::new("Flathub is turned off here"));
    }
    Ok(true)
}

/// Sets Flathub up there. An error when there is a source of that name by now: whose it is, isn't
/// known, and it is left as it is.
fn add_flathub(installation: &Installation, stop: &Cancellable) -> Result<(), Error> {
    let remote = Remote::from_file(FLATHUB, &Bytes::from_static(FLATHUB_REPO))?;
    // The library reads the key from the description, but doesn't write down that commits and
    // summaries are checked against it.
    remote.set_gpg_verify(true);
    installation.add_remote(&remote, false, Some(stop))
}

fn refresh(stop: &Cancellable) -> Result<(), Failed> {
    let ours = our_own(stop)?;
    let mut last = 0;
    let mut progress = |_: &str, percent: u32, _: bool| {
        let percent = percent.min(100) as u8;
        if percent > last {
            last = percent;
            tell(&Event::Progress(Progress { percent }));
        }
    };
    ours.update_appstream_full_sync(FLATHUB, None, Some(&mut progress), Some(stop))
        .map_err(failed("Flathub's catalogue can't be fetched"))
}

fn plan(id: &str, branch: &str, stop: &Cancellable) -> Result<Plan, Failed> {
    let users = the_users(stop)?;
    let is_set_up = has_flathub(&users, stop)?;
    let place = if is_set_up {
        users.clone()
    } else {
        our_own(stop)?
    };
    let transaction = transaction(&place, stop)?;
    if !is_set_up {
        // The runtimes the person has count as there.
        transaction.add_dependency_source(&users);
    }
    let found = Rc::new(RefCell::new(None));
    let kept = found.clone();
    let wanted = (id.to_owned(), branch.to_owned());
    run_install(&transaction, id, branch, stop, move |transaction| {
        *kept.borrow_mut() = Some(planned(transaction, &wanted.0, &wanted.1, !is_set_up));
        false
    })
    .or_else(|e| match &*found.borrow() {
        // That is how it ends where it was told not to go on.
        Some(_) => Ok(()),
        None => Err(e),
    })?;
    found
        .take()
        .unwrap_or_else(|| Err(Failed::new("Flatpak finds nothing to install")))
}

fn install(approved: &Plan, stop: &Cancellable) -> Result<(), Failed> {
    let users = the_users(stop)?;
    let places = Places::here();
    if has_flathub(&users, stop)? {
        return install_from(&users, approved, stop, || {});
    }
    if !approved.adds_flathub {
        return Err(Failed::changed("Flathub isn't set up any more"));
    }
    let note = Adding::begin(&places)
        .map_err(|e| Failed::new(format!("Flathub can't be set up now: {e}")))?;
    // As the sources are now: the library goes by what it read of them before.
    let _ = users.drop_caches(Some(stop));
    if has_flathub(&users, stop)? {
        let _ = note.done();
        return install_from(&users, approved, stop, || {});
    }
    if let Err(e) = add_flathub(&users, stop) {
        // Unless the person was quicker, what there is of it is ours.
        if e.matches(libflatpak::Error::AlreadyInstalled) || without_flathub(&users) {
            let _ = note.done();
        }
        return Err(failed("Flathub can't be set up")(e));
    }
    let note = Rc::new(note);
    noted(&note);
    let _ = users.drop_caches(Some(stop));
    // Before anything is fetched, Flatpak may write down what Flathub says of itself: that is this
    // install's doing too.
    let of = note.clone();
    let installed = install_from(&users, approved, stop, move || noted(&of));
    // It takes minutes, in which the person may have added Flathub themselves.
    if installed.is_ok() || !note.is_ours() || without_flathub(&users) {
        let _ = note.done();
    }
    installed
}

/// Without it, a killed install leaves Flathub there.
fn noted(note: &Adding) {
    if let Err(e) = note.added() {
        eprintln!("skyarch-flatpak: noting that Flathub was added: {e}");
    }
}

/// Takes Flathub away again, as it was before. It stays where something of Flathub's is installed
/// already. Whether that is settled.
fn without_flathub(users: &Installation) -> bool {
    const NEVER: Option<&Cancellable> = None;
    if users.remote_by_name(FLATHUB, NEVER).is_err() {
        return true;
    }
    match users.remove_remote(FLATHUB, NEVER) {
        Ok(()) => true,
        Err(e) if e.matches(libflatpak::Error::RemoteUsed) => true,
        Err(e) => {
            eprintln!("skyarch-flatpak: Flathub isn't taken away: {}", e.message());
            false
        }
    }
}

/// Does what an install couldn't that was killed: takes Flathub away, if it is there because of that
/// install and nobody else.
fn tidy(stop: &Cancellable) {
    let Some(note) = Adding::left(&Places::here()) else {
        return;
    };
    if !note.is_ours() || the_users(stop).is_ok_and(|users| without_flathub(&users)) {
        let _ = note.done();
    }
}

/// Installs what was approved; `begins` is told right before anything is fetched.
fn install_from(
    users: &Installation,
    approved: &Plan,
    stop: &Cancellable,
    begins: impl Fn() + 'static,
) -> Result<(), Failed> {
    let transaction = transaction(users, stop)?;
    tell_progress(&transaction);
    let refused = Rc::new(RefCell::new(None));
    let kept = refused.clone();
    let covers = approved.clone();
    run_install(
        &transaction,
        &approved.id,
        &approved.branch,
        stop,
        move |transaction| {
            let now = planned(transaction, &covers.id, &covers.branch, false);
            let why = match now {
                Ok(now) => covers.differs(&now).map(Failed::changed),
                Err(why) => Some(why),
            };
            let goes_on = why.is_none();
            begins();
            *kept.borrow_mut() = why;
            goes_on
        },
    )
    .map_err(|e| refused.take().unwrap_or(e))
}

fn transaction(place: &Installation, stop: &Cancellable) -> Result<Transaction, Failed> {
    let transaction = Transaction::for_installation(place, Some(stop))
        .map_err(failed("Flatpak can't be used"))?;
    transaction.set_no_interaction(true);
    // Runtimes that are installed for everybody are used, not fetched again.
    transaction.add_default_dependency_sources();
    // A translation that can't be fetched keeps no app from being installed. The binding calls the
    // flag for an error that isn't fatal `FATAL`.
    transaction.connect_operation_error(|_, _, _, details| {
        details.contains(TransactionErrorDetails::FATAL)
    });
    Ok(transaction)
}

/// Installs the app, if `ready` agrees once it is known what that comes to.
fn run_install(
    transaction: &Transaction,
    id: &str,
    branch: &str,
    stop: &Cancellable,
    ready: impl Fn(&Transaction) -> bool + 'static,
) -> Result<(), Failed> {
    if !is_app_id(id) || branch.is_empty() || branch.contains('/') {
        return Err(Failed::new(format!("{id:?} is no app's ID")));
    }
    transaction
        .add_install(FLATHUB, &reference(id, ARCH, branch), &[])
        .map_err(failed("it can't be installed"))?;
    transaction.connect_ready(ready);
    transaction
        .run(Some(stop))
        .map_err(failed("it can't be installed"))
}

/// What `transaction` is about to do, if it is what installing the app takes, and nothing comes from
/// elsewhere.
fn planned(
    transaction: &Transaction,
    id: &str,
    branch: &str,
    adds_flathub: bool,
) -> Result<Plan, Failed> {
    let app = reference(id, ARCH, branch);
    let mut plan = Plan {
        id: id.to_owned(),
        branch: branch.to_owned(),
        commit: String::new(),
        metadata: Metadata::default(),
        download: 0,
        installed: 0,
        with: Vec::new(),
        elsewhere: Vec::new(),
        drops: Vec::new(),
        adds_flathub,
    };
    for operation in transaction.operations() {
        if operation.is_skipped() {
            continue;
        }
        let what = operation.get_ref().unwrap_or_default().to_string();
        let source = operation.remote().unwrap_or_default();
        match operation.operation_type() {
            TransactionOperationType::Install if source == FLATHUB => {}
            // One that is there already, from wherever the person had it.
            TransactionOperationType::Update if what != app => {}
            TransactionOperationType::Install | TransactionOperationType::Update => {
                return Err(Failed::new(format!(
                    "{what} would come from {source}, not from Flathub"
                )));
            }
            // An update can leave a runtime with nothing that uses it.
            TransactionOperationType::Uninstall if !what.starts_with("app/") => {
                plan.drops.push(what);
                continue;
            }
            _ => return Err(Failed::new(format!("something else would change: {what}"))),
        }
        plan.download += operation.download_size();
        plan.installed += operation.installed_size();
        // Flatpak has it for all it fetches: what doesn't say what it is isn't fetched.
        let file = operation
            .metadata()
            .ok_or_else(|| Failed::new(format!("Flathub doesn't say what {what} is")))?;
        let metadata = read(&file).map_err(|e| {
            Failed::new(format!(
                "what {what} may reach can't be read, so it isn't installed: {e}"
            ))
        })?;
        plan.elsewhere.extend(Elsewhere::of(&what, &metadata));
        if what == app {
            plan.commit = operation.commit().unwrap_or_default().to_string();
            plan.metadata = metadata;
        } else {
            plan.with.push(what);
        }
    }
    plan.with.sort();
    plan.drops.sort();
    // What it may reach is in there: without it the person can't be asked.
    if plan.commit.is_empty() || plan.metadata.is_empty() {
        return Err(Failed::new("Flathub doesn't say what the app may reach"));
    }
    Ok(plan)
}

/// Every value of an app's metadata as GLib reads it, which is what Flatpak goes by. One that it can't
/// read is an error, as it is to Flatpak: what isn't known can't be told, and nothing is left out.
///
/// GLib reads a value as a list whenever it can read it at all. As one text it can't read `\;`, which
/// only means something in a list. Flatpak reads the lists of what an app may reach as such, and takes
/// a value it wants as one text for none if it has that in it. Here it stands for its items then, which
/// is no word that says a permission is small.
fn read(file: &KeyFile) -> Result<Metadata, String> {
    let named = |name: &GStr| {
        // GLib doesn't look at the names' encoding, and the binding takes it for granted.
        let name = std::str::from_utf8(name.as_bytes());
        name.map(str::to_owned)
            .map_err(|_| "a name in it isn't text".to_owned())
    };
    let mut metadata = Metadata::default();
    for group in file.groups().iter() {
        let group = named(group.to_gstr())?;
        let keys = file.keys(&group).map_err(|e| e.message().to_owned())?;
        for key in keys.iter() {
            let key = named(key.to_gstr())?;
            let list = file.string_list(&group, &key);
            let list = list.map_err(|e| e.message().to_owned())?;
            let list: Vec<String> = list.iter().map(ToString::to_string).collect();
            let text = match file.string(&group, &key) {
                Ok(text) => text.into(),
                Err(_) => list.join(";"),
            };
            metadata.insert(&group, &key, Value { text, list });
        }
    }
    Ok(metadata)
}

/// Tells how far all of `transaction` is, by what each part of it fetches.
fn tell_progress(transaction: &Transaction) {
    // What the parts before this one fetched, and this one's size.
    let before = Rc::new(Cell::new((0_u64, 0_u64)));
    let telling = Rc::new(RefCell::new(Telling::new(Instant::now())));
    transaction.connect_new_operation(move |transaction, operation, progress| {
        // Even a part that is there already takes a moment.
        let size = |bytes: u64| bytes.max(1_000_000);
        let total: u64 = transaction
            .operations()
            .iter()
            .filter(|o| !o.is_skipped())
            .map(|o| size(o.download_size()))
            .sum();
        let (done, was) = before.get();
        let (done, this) = (done + was, size(operation.download_size()));
        before.set((done, this));
        progress.set_update_frequency(EVERY);
        let telling = telling.clone();
        progress.connect_changed(move |progress| {
            let part = progress.progress().clamp(0, 100) as u64;
            let percent = (done * 100 + this * part) / total.max(1);
            let percent = percent.min(100) as u8;
            let bytes = progress.bytes_transferred();
            let now = telling.borrow_mut().tells(percent, bytes, Instant::now());
            if let Some(now) = now {
                tell(&Event::Progress(now));
            }
        });
    });
}

/// What there is that is newer, of what this user has from Flathub.
fn updates(stop: &Cancellable) -> Result<Updates, Failed> {
    let users = the_users(stop)?;
    if !has_flathub(&users, stop)? {
        return Ok(Updates::default());
    }
    let found = Rc::new(RefCell::new(None));
    let kept = found.clone();
    let of = users.clone();
    let ran = run_updates(
        &users,
        stop,
        |_| {},
        move |transaction| {
            *kept.borrow_mut() = Some(newer(&of, transaction));
            false
        },
    );
    match (found.take(), ran) {
        // That is how it ends where it was told not to go on.
        (Some(found), _) => found,
        (None, Ok(())) => Ok(Updates::default()),
        (None, Err(why)) => Err(why),
    }
}

/// Updates it all, if that is covered by what was shown.
fn update(shown: &Updates, stop: &Cancellable) -> Result<(), Failed> {
    let users = the_users(stop)?;
    if !has_flathub(&users, stop)? {
        return Err(Failed::changed("Flathub isn't set up any more"));
    }
    let refused = Rc::new(RefCell::new(None));
    let kept = refused.clone();
    let (of, shown) = (users.clone(), shown.clone());
    run_updates(&users, stop, tell_progress, move |transaction| {
        let why = match newer(&of, transaction) {
            Ok(now) => shown.differs(&now).map(Failed::changed),
            Err(why) => Some(why),
        };
        let goes_on = why.is_none();
        *kept.borrow_mut() = why;
        goes_on
    })
    .map_err(|e| refused.take().unwrap_or(e))
}

/// Updates all that has a newer version on Flathub, if `ready` agrees once it is known what that comes to.
fn run_updates(
    users: &Installation,
    stop: &Cancellable,
    prepare: impl Fn(&Transaction),
    ready: impl Fn(&Transaction) -> bool + 'static,
) -> Result<(), Failed> {
    let cant = "the apps can't be updated";
    let all = users
        .list_installed_refs_for_update(Some(stop))
        .map_err(failed(cant))?;
    let transaction = transaction(users, stop)?;
    let mut any = false;
    for one in all
        .iter()
        .filter(|r| r.origin().as_deref() == Some(FLATHUB))
    {
        let name = one.format_ref().unwrap_or_default();
        transaction
            .add_update(&name, &[], None)
            .map_err(failed(cant))?;
        any = true;
    }
    if !any {
        return Ok(());
    }
    prepare(&transaction);
    transaction.connect_ready(ready);
    transaction.run(Some(stop)).map_err(failed(cant))
}

/// What `transaction`, of updates, is about to do, if nothing comes from elsewhere and no app goes.
fn newer(users: &Installation, transaction: &Transaction) -> Result<Updates, Failed> {
    let mut updates = Updates::default();
    for operation in transaction.operations() {
        if operation.is_skipped() {
            continue;
        }
        let what = operation.get_ref().unwrap_or_default().to_string();
        let source = operation.remote().unwrap_or_default();
        match operation.operation_type() {
            TransactionOperationType::Install | TransactionOperationType::Update => {}
            // A runtime that nothing uses any more.
            TransactionOperationType::Uninstall if !what.starts_with("app/") => continue,
            _ => return Err(Failed::new(format!("something else would change: {what}"))),
        }
        if source != FLATHUB {
            return Err(Failed::new(format!(
                "{what} would come from {source}, not from Flathub"
            )));
        }
        updates.download += operation.download_size();
        let Some(id) = what.strip_prefix("app/").and_then(|w| w.split('/').next()) else {
            updates.with.push(what);
            continue;
        };
        let file = operation
            .metadata()
            .ok_or_else(|| Failed::new(format!("Flathub doesn't say what {what} is")))?;
        let unread = |e: String| {
            Failed::new(format!(
                "what {what} may reach can't be read, so it isn't updated: {e}"
            ))
        };
        let reaches = |metadata: &Metadata| -> Vec<String> {
            let all = permissions(id, metadata).into_iter();
            all.map(|permission| permission.what).collect()
        };
        let now = reaches(&read(&file).map_err(unread)?);
        let here = is_here(users, &what)
            .ok_or_else(|| Failed::changed(format!("{what} isn't installed any more")))?;
        let before = KeyFile::new();
        let old = here
            .load_metadata(None::<&Cancellable>)
            .and_then(|old| before.load_from_bytes(&old, KeyFileFlags::NONE));
        old.map_err(|e| unread(e.message().to_owned()))?;
        let before = reaches(&read(&before).map_err(unread)?);
        updates.apps.push(Newer {
            name: here
                .appdata_name()
                .map_or_else(|| id.to_owned(), Into::into),
            from: here.commit().unwrap_or_default().into(),
            reaches: now.into_iter().filter(|r| !before.contains(r)).collect(),
            reference: what,
        });
    }
    updates.apps.sort_by(|a, b| a.name.cmp(&b.name));
    updates.with.sort();
    Ok(updates)
}

/// The installed app that Flatpak calls `reference`.
fn is_here(users: &Installation, reference: &str) -> Option<InstalledRef> {
    let mut parts = reference.split('/').skip(1);
    let (id, arch, branch) = (parts.next()?, parts.next()?, parts.next()?);
    let found = users.installed_ref(
        RefKind::App,
        id,
        Some(arch),
        Some(branch),
        None::<&Cancellable>,
    );
    found.ok()
}

/// What removing the app comes to. When its `data` is to go too, it has to be sure who else uses that.
fn look(id: &str, data: bool, stop: &Cancellable) -> Result<Installed, Failed> {
    if !is_app_id(id) {
        return Err(Failed::new(format!("{id:?} is no app's ID")));
    }
    // The one that starts, whatever branch and architecture it is of. Asked for without a branch,
    // `installed_ref` would look for `master`, and Flathub's are `stable`.
    let users = the_users(stop)?;
    let app = users
        .current_installed_app(id, Some(stop))
        .map_err(failed("it isn't installed for this user"))?;
    if Instance::all()
        .iter()
        .any(|i| i.is_running() && i.app().is_some_and(|app| app == id))
    {
        return Err(Failed::changed("it is running: close it first"));
    }
    let mut installed = Installed {
        id: id.to_owned(),
        arch: app.arch().unwrap_or_default().into(),
        branch: app.branch().unwrap_or_default().into(),
        commit: app.commit().unwrap_or_default().into(),
        size: app.installed_size(),
        data: match Places::here().data_of(id) {
            None => Data::Nothing,
            Some(dir) if dir.is_symlink() => Data::Linked,
            Some(dir) => Data::Folder(size_of(&dir)),
        },
        origin: app.origin().unwrap_or_default().into(),
        with: Vec::new(),
        shared: Vec::new(),
    };
    installed.shared = match elsewhere(&users, &installed, stop) {
        Err(e) if data => {
            return Err(failed("it can't be told who else uses its data")(e));
        }
        shared => shared.unwrap_or_default(),
    };
    // What goes with it is found out as it is for the removal itself, which then doesn't begin.
    let found = Rc::new(RefCell::new(None));
    let kept = found.clone();
    let ended = run_removal(&users, &installed, stop, move |all| {
        *kept.borrow_mut() = Some(all);
        false
    });
    let all: Vec<String> = match found.take() {
        Some(all) => all,
        None => {
            return Err(ended
                .err()
                .unwrap_or_else(|| Failed::new("nothing would go")));
        }
    };
    let more = all.into_iter().filter(|r| !installed.takes(r)).collect();
    installed.with = more;
    Ok(installed)
}

/// Where else `app` is installed, in words.
fn elsewhere(
    users: &Installation,
    app: &Installed,
    stop: &Cancellable,
) -> Result<Vec<String>, Error> {
    let there = |place: &Installation| -> Result<Vec<Installed>, Error> {
        let apps = place.list_installed_refs_by_kind(RefKind::App, Some(stop))?;
        Ok(apps
            .into_iter()
            .filter(|other| other.name().is_some_and(|name| name == app.id))
            .map(|other| Installed {
                arch: other.arch().unwrap_or_default().into(),
                branch: other.branch().unwrap_or_default().into(),
                ..app.clone()
            })
            .collect())
    };
    let mut all: Vec<String> = there(users)?
        .iter()
        .filter(|other| other.reference() != app.reference())
        .map(|other| format!("as {} for {}", other.branch, other.arch))
        .collect();
    for system in libflatpak::functions::system_installations(Some(stop))? {
        if !there(&system)?.is_empty() {
            all.push("for everybody on this computer".into());
            break;
        }
    }
    Ok(all)
}

/// Removes `app` and what goes with it, if `ready` agrees once it is known what that is.
fn run_removal(
    users: &Installation,
    app: &Installed,
    stop: &Cancellable,
    ready: impl Fn(Vec<String>) -> bool + 'static,
) -> Result<(), Failed> {
    let transaction = Transaction::for_installation(users, Some(stop))
        .map_err(failed("Flatpak can't be used"))?;
    transaction.set_no_interaction(true);
    let reference = app.reference();
    transaction
        .add_uninstall(&reference)
        .map_err(failed("it can't be removed"))?;
    // The app is what counts: a part of it that can't be removed is left behind, and said.
    transaction.connect_operation_error(move |_, operation, e, _| {
        let what = operation.get_ref().unwrap_or_default();
        eprintln!("skyarch-flatpak: {what} isn't removed: {}", e.message());
        what != reference.as_str()
    });
    transaction.connect_ready(move |transaction| {
        let mut all = Vec::new();
        for operation in transaction.operations() {
            if operation.operation_type() != TransactionOperationType::Uninstall {
                return false;
            }
            all.push(operation.get_ref().unwrap_or_default().to_string());
        }
        ready(all)
    });
    transaction
        .run(Some(stop))
        .map_err(failed("it can't be removed"))
}

/// How much `dir` holds, without following links.
fn size_of(dir: &Path) -> u64 {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| Some((entry.metadata().ok()?, entry.path())))
        .map(|(is, path)| {
            if is.is_dir() {
                size_of(&path)
            } else {
                is.len()
            }
        })
        .sum()
}

fn remove(approved: &Installed, data: bool, stop: &Cancellable) -> Result<(), Failed> {
    let now = look(&approved.id, data, stop)?;
    if let Some(why) = approved.differs(&now, data) {
        return Err(Failed::changed(why));
    }
    let covers = approved.clone();
    run_removal(&the_users(stop)?, approved, stop, move |all| {
        all.iter().all(|reference| covers.takes(reference))
    })?;
    // The app is gone. Whether its data is too, the daemon sees for itself.
    if data
        && let Some(dir) = Places::here().data_of(&approved.id)
        && let Err(e) = delete_data(&dir, || stop.is_cancelled())
    {
        eprintln!("skyarch-flatpak: {} isn't deleted: {e}", dir.display());
    }
    Ok(())
}

/// These need Flatpak's library, but no root, network or app: everything is in a directory of their
/// own.
#[cfg(test)]
mod tests {
    use super::*;

    const NEVER: Option<&Cancellable> = None;

    #[test]
    fn flathub_is_set_up_with_its_signatures_checked() {
        let dir = std::env::temp_dir().join(format!("skyarch-flathub-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let place = Installation::for_path(&File::for_path(&dir), true, NEVER).unwrap();
        let stop = Cancellable::new();
        assert_eq!(has_flathub(&place, &stop), Ok(false));
        add_flathub(&place, &stop).unwrap();
        assert_eq!(has_flathub(&place, &stop), Ok(true));
        // One that is there is left as it is.
        let again = add_flathub(&place, &stop).unwrap_err();
        assert!(again.matches(libflatpak::Error::AlreadyInstalled));
        let config = fs::read_to_string(dir.join("repo/config")).unwrap();
        for line in [
            "url=https://dl.flathub.org/repo/",
            "gpg-verify=true",
            "gpg-verify-summary=true",
        ] {
            assert!(config.lines().any(|l| l == line), "{line}:\n{config}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Puts a version of an app or a runtime into `repo`.
    fn publish(dir: &Path, repo: &Path, kind: &str, id: &str, metadata: &str, content: &str) {
        let of = dir.join(format!("build-{id}"));
        let _ = fs::remove_dir_all(&of);
        let files = if kind == "app" { "files" } else { "usr" };
        for folder in [files, "export", "files"] {
            fs::create_dir_all(of.join(folder)).unwrap();
        }
        fs::write(of.join(files).join("content"), content).unwrap();
        fs::write(of.join("metadata"), metadata).unwrap();
        let mut export = std::process::Command::new("flatpak");
        export.args(["build-export", "--disable-sandbox"]);
        if kind != "app" {
            export.arg("--runtime");
        }
        let done = export.arg(repo).arg(&of).arg("stable").output().unwrap();
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
    }

    #[test]
    #[ignore = "needs the program flatpak: makes a repository and an installation in a folder of its own"]
    fn newer_versions_are_found_and_only_then_updated() {
        let dir = std::env::temp_dir().join(format!("skyarch-newer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let repo = dir.join("repo");
        let runtime = format!("org.example.Base/{ARCH}/stable");
        let base = format!("[Runtime]\nname=org.example.Base\nruntime={runtime}\nsdk={runtime}\n");
        publish(&dir, &repo, "runtime", "org.example.Base", &base, "1");
        let app = |id: &str, shares: &str| {
            format!("[Application]\nname={id}\nruntime={runtime}\nsdk={runtime}\n{shares}")
        };
        publish(
            &dir,
            &repo,
            "app",
            "org.example.Maps",
            &app("org.example.Maps", ""),
            "1",
        );
        publish(
            &dir,
            &repo,
            "app",
            "org.example.Same",
            &app("org.example.Same", ""),
            "1",
        );

        let stop = Cancellable::new();
        let place = dir.join("installation");
        let users = Installation::for_path(&File::for_path(&place), true, NEVER).unwrap();
        let remote = Remote::new(FLATHUB);
        remote.set_url(&format!("file://{}", repo.display()));
        remote.set_gpg_verify(false);
        users.add_remote(&remote, false, NEVER).unwrap();
        for id in ["org.example.Maps", "org.example.Same"] {
            run_install(
                &transaction(&users, &stop).unwrap(),
                id,
                "stable",
                &stop,
                |_| true,
            )
            .unwrap();
        }
        let look = || {
            let found = Rc::new(RefCell::new(Updates::default()));
            let (kept, of) = (found.clone(), users.clone());
            let _ = run_updates(
                &users,
                &stop,
                |_| {},
                move |transaction| {
                    *kept.borrow_mut() = newer(&of, transaction).unwrap();
                    false
                },
            );
            found.take()
        };
        assert!(look().is_empty());

        let shares = "[Context]\nshared=network;\n";
        publish(
            &dir,
            &repo,
            "app",
            "org.example.Maps",
            &app("org.example.Maps", shares),
            "2",
        );
        let content = place.join("app/org.example.Maps/current/active/files/content");
        let found = look();
        assert_eq!(found.apps.len(), 1, "{found:?}");
        assert_eq!(found.apps[0].name, "org.example.Maps");
        assert_eq!(found.apps[0].reaches, ["the network"]);
        assert!(found.with.is_empty());
        let active = fs::read_link(place.join("app/org.example.Maps/current/active")).unwrap();
        assert_eq!(active.to_str(), Some(found.apps[0].from.as_str()));
        assert_eq!(fs::read_to_string(&content).unwrap(), "1");

        run_updates(&users, &stop, tell_progress, |_| true).unwrap();
        assert_eq!(fs::read_to_string(&content).unwrap(), "2");
        assert!(look().is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn metadata_is_what_glib_reads() {
        let file = KeyFile::new();
        let text = "[Context]\nfilesystems=~/My\\sGames\\;x;\u{a0}host;\n\
            filesystems\u{a0}=home;\n[Context]\nshared = network;ipc;\n";
        file.load_from_data(text, libflatpak::glib::KeyFileFlags::NONE)
            .unwrap();
        let read = read(&file).unwrap();
        assert_eq!(
            read.list("Context", "filesystems"),
            ["~/My Games;x", "\u{a0}host"]
        );
        assert_eq!(read.list("Context", "shared"), ["network", "ipc"]);
        assert_eq!(read.text("Context", "shared"), Some("network;ipc;"));
        // As one text GLib has none for it, and it is told as it stands.
        let folders = Some("~/My Games;x;\u{a0}host");
        assert_eq!(read.text("Context", "filesystems"), folders);
        assert_eq!(read.list("Context", "filesystems\u{a0}"), ["home"]);
        assert_eq!(read.group("Context").count(), 3);
    }

    #[test]
    fn metadata_that_glib_cant_read_is_an_error() {
        let read = |text: &str| {
            let file = KeyFile::new();
            file.load_from_data(text, libflatpak::glib::KeyFileFlags::NONE)
                .unwrap();
            read(&file)
        };
        assert!(read("[Context]\nshared=network;\n").is_ok());
        // Whatever else there is, and whether or not Flatpak looks at the key.
        for value in ["home;a\\qb;", "home;\\"] {
            for key in ["filesystems", "x-unknown"] {
                let text = format!("[Context]\nshared=network;\n{key}={value}\n");
                let why = read(&text).unwrap_err();
                assert!(why.contains(key), "{text}: {why}");
            }
        }
        // A policy that only looks like one of the small ones isn't taken for it.
        let policy = read("[Session Bus Policy]\norg.example.X=none\\;\n").unwrap();
        assert_eq!(
            policy.text("Session Bus Policy", "org.example.X"),
            Some("none;")
        );
    }
}
