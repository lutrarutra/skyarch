//! The copy of Arch that skyarch's computers get their system from: docs/arch-copy.md.
//!
//! ```text
//! arch/x86_64/tested.db .db.sig .files .files.sig       the tested list: skyarch's packages and Arch's, in one
//! arch/x86_64/<package>.pkg.tar.zst  …zst.sig           never overwritten; there as long as a list names it
//! arch/lists/x86_64/20261225T100000Z/tested.db …        every tested list there was, to go back to
//! arch/candidates/x86_64/20261226T041700Z/tested.db …   one that is to be tried, with those of skyarch's packages
//!                                                       that aren't out yet, and `about`
//! arch/candidates/x86_64/newest                         the time of the last one with today's Arch
//! arch/held/x86_64                                      why no list of a new day is to be taken
//! ```
//!
//! Nothing here writes or deletes anything outside `arch/`: skyarch's own packages and images are in the same storage.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::list::{self, Package};
use crate::merge::{Entry, Lists};
use crate::publish::{self, Place, TIME, fetch_list, present, saved_lists};
use crate::sign::{Keyring, Signer, Upstream, signature_of};
use crate::store::{LIST, Object, PACKAGE, Store};
use crate::{Result, Temporary, known_arch, make_folder, output_with, read, setting};
use crate::{sha256, time, tool, write};

/// pacman's name for the list.
const NAME: &str = "tested";
/// How long a list and its packages stay after the next one.
const KEEP: &str = "30 days ago";
/// How long one stays that was tried, or was to be.
const KEEP_CANDIDATES: &str = "7 days ago";
/// How many packages are fetched at once: the mirrors are other people's.
const WORKERS: usize = 4;
/// How often the lists are read again, if the mirror has replaced packages since.
const ROUNDS: u32 = 5;
/// More packages than this without a signature that pacman takes, and something else is wrong.
const MAX_UNSIGNED: usize = 10;
/// More failures than this, and it isn't worth going on.
const MAX_FAILURES: usize = 20;

/// The tested list of a kind of computer.
fn tested(arch: &str) -> Place {
    Place {
        name: NAME,
        here: format!("arch/{arch}"),
        saved: format!("arch/lists/{arch}"),
    }
}

fn candidates(arch: &str) -> String {
    format!("arch/candidates/{arch}")
}

fn held(arch: &str) -> String {
    format!("arch/held/{arch}")
}

/// The copy for one kind of computer.
struct Copy<'a> {
    store: &'a Store,
    keyring: &'a Keyring,
    arch: &'a str,
    place: Place,
}

/// One of Arch's repositories.
struct Source {
    name: &'static str,
    /// Where its list is.
    list: String,
    /// Where its packages are, the first choice first.
    packages: Vec<String>,
}

/// Arch's repositories for this kind of computer, in the order in which one goes before the other.
fn sources(arch: &str) -> Result<Vec<Source>> {
    // For trying it, on this computer.
    let other = setting("SKYARCH_UPSTREAM").ok();
    if let Some(other) = &other
        && !other.starts_with("http://127.0.0.1:")
    {
        return Err("SKYARCH_UPSTREAM is only for trying this, on this computer".into());
    }
    let names: &[&'static str] = match arch {
        "x86_64" => &["core", "extra", "multilib"],
        // Asahi's come first on a Mac: its grub, for one, is to win.
        _ => &["asahi-alarm", "core", "extra", "alarm", "aur"],
    };
    let source = |name: &'static str| {
        let (list, others) = match (&other, arch, name) {
            (Some(other), _, _) => (format!("{other}/{arch}/{name}"), vec![]),
            // The lists of Arch's own mirror, as the other keeps what it has fetched for a while, each for itself. For the
            // packages that does no harm, and it is made for many requests.
            (None, "x86_64", _) => (
                format!("https://geo.mirror.pkgbuild.com/{name}/os/x86_64"),
                vec![format!(
                    "https://fastly.mirror.pkgbuild.com/{name}/os/x86_64"
                )],
            ),
            (None, _, "asahi-alarm") => (
                "https://github.com/asahi-alarm/asahi-alarm/releases/download/aarch64".into(),
                vec![],
            ),
            // The one of its mirrors with HTTPS. mirror.archlinuxarm.org names another one each time, and they aren't all
            // of the same age.
            (None, _, _) => (
                format!("https://fl.us.mirror.archlinuxarm.org/aarch64/{name}"),
                vec![],
            ),
        };
        let packages = others.into_iter().chain([list.clone()]).collect();
        Source {
            name,
            list,
            packages,
        }
    };
    Ok(names.iter().map(|name| source(name)).collect())
}

// ------------------------------------------------------------------------------------------------------- fetching

/// What became of a package that was to be fetched.
enum Fetched {
    Done,
    /// The mirror has another one by now.
    Gone,
    /// pacman wouldn't take its signature.
    Unsigned,
}

/// Fetches what is new in Arch into the copy, and writes the list of it into `work`: `arch.db` and `arch.files`, for
/// `candidate`. False if the time was up before all was there; the next one goes on from there. It has no signing key.
pub fn fetch(arch: &str, work: &Path, minutes: Option<&str>) -> Result<bool> {
    known_arch(arch)?;
    let minutes: Option<u64> = minutes
        .map(|m| m.parse().map_err(|_| format!("{m:?} isn't minutes")))
        .transpose()?;
    let end = minutes.map(|m| Instant::now() + Duration::from_secs(60 * m));
    let store = Store::open()?;
    let keyring = Keyring::open()?;
    let upstream = Upstream::open()?;
    let sources = sources(arch)?;
    let place = tested(arch);
    let folder = Temporary::large()?;

    // What a list of ours says is in the copy is there with that sum.
    let mut vouched: BTreeMap<String, Package> = BTreeMap::new();
    let now = present(&store, &keyring, &place, &folder.0.join("tested"))?.unwrap_or_default();
    let mut ours = Vec::new();
    if !now.is_empty() {
        ours.push(folder.0.join("tested/list"));
    }
    if let Some(newest) = newest(&store, arch, &folder.0)? {
        let to = folder.0.join("newest");
        if let Some(list) = candidate_list(&store, &keyring, arch, &newest, &to)? {
            vouched.extend(list.into_values().map(|p| (p.file.clone(), p)));
            ours.push(to);
        }
    }
    vouched.extend(now.into_values().map(|p| (p.file.clone(), p)));
    let copy = Copy {
        store: &store,
        keyring: &keyring,
        arch,
        place: place.clone(),
    };
    let mut there = whole(&place, &store.all(&format!("{}/", place.here))?);
    println!("{arch}: {} packages are in the copy", there.len());

    let mut unsigned = BTreeSet::new();
    for round in 1..=ROUNDS {
        let folder = folder.0.join(format!("round-{round}"));
        let mut all = snapshot(arch, &sources, &folder)?;
        for name in &unsigned {
            all.lists.entries.remove(name);
        }
        // Ours win in the list that is made of it, and their files' names in the copy are for ours.
        all.lists.split_off(list::ours(arch));
        keep_what_is_there(&copy, &mut all, &ours, &vouched, &mut there, &folder)?;
        let missing = all.lists.entries.values();
        let missing = missing.filter(|entry| !there.contains(&entry.package.file));
        let mut missing: Vec<&Entry> = missing.collect();
        // The unusual names first: should the store give those out under another name, that shows at once.
        missing.sort_by_key(|entry| list::plain(&entry.package.file));
        let size: u64 = missing.iter().map(|entry| entry.size).sum();
        let (n, of) = (missing.len(), all.lists.entries.len());
        println!(
            "{arch}: {n} of {of} packages are to be fetched, {}",
            gb(size)
        );

        let fetched = fetch_all(&store, &upstream, &place, &all, missing, &folder, end)?;
        there.extend(fetched.done);
        unsigned.extend(fetched.unsigned);
        if unsigned.len() > MAX_UNSIGNED {
            return Err(format!(
                "pacman wouldn't take the signatures of {} packages: are the keys of today?",
                unsigned.len()
            ));
        }
        if fetched.time_is_up {
            println!(
                "{arch}: the time is up. What is there stays, and the next one goes on from there"
            );
            return Ok(false);
        }
        if fetched.gone == 0 {
            for name in &unsigned {
                println!(
                    "::warning::{arch}: {name} is left out: pacman wouldn't take its signature"
                );
                all.lists.entries.remove(name);
            }
            make_folder(work)?;
            all.lists
                .pack(&work.join("arch.db"), &work.join("arch.files"))?;
            println!(
                "{arch}: all of Arch is there, {} packages",
                all.lists.entries.len()
            );
            return Ok(true);
        }
        println!(
            "{arch}: {} packages were replaced meanwhile: the lists are read again",
            fetched.gone
        );
        if round < ROUNDS {
            sleep(patience(60)?);
        }
    }
    Err(format!(
        "{arch}: the lists name packages that the mirror doesn't have, also after {ROUNDS} times"
    ))
}

/// How long to wait for a mirror; less while this is tried.
fn patience(seconds: u64) -> Result<Duration> {
    match setting("SKYARCH_PATIENCE") {
        Ok(other) => other
            .parse()
            .map(Duration::from_secs)
            .map_err(|_| "SKYARCH_PATIENCE isn't seconds".into()),
        Err(_) => Ok(Duration::from_secs(seconds)),
    }
}

fn gb(size: u64) -> String {
    format!("{}.{} GB", size / 1_000_000_000, size / 100_000_000 % 10)
}

/// Arch's lists at one moment, and where each package comes from.
struct Snapshot {
    lists: Lists,
    from: BTreeMap<String, Vec<String>>,
}

/// Reads the lists of all repositories, until they are the same twice: then the mirror wasn't just replacing them.
fn snapshot(arch: &str, sources: &[Source], work: &Path) -> Result<Snapshot> {
    make_folder(work)?;
    let get = |source: &Source, end: &str, to: &Path| {
        let address = format!("{}/{}.{end}", source.list, source.name);
        match Store::fetch(&address, to)? {
            true => Ok(()),
            false => Err(format!("{address} isn't there")),
        }
    };
    let file = |source: &Source, end: &str| work.join(format!("{}.{end}", source.name));
    let mut last = Vec::new();
    for tries in 0.. {
        let mut sums = Vec::new();
        for source in sources {
            get(source, "db", &file(source, "db"))?;
            sums.push(sha256(&file(source, "db"))?);
        }
        if sums == last {
            break;
        }
        if tries == 6 {
            return Err(format!(
                "{arch}: the lists are others each time they are read"
            ));
        }
        last = sums;
        // Large ones, so the lists are seen again some moments later. They may be of another age.
        for source in sources {
            get(source, "files", &file(source, "files"))?;
        }
        sleep(patience(10)?);
    }
    let mut all = Lists::default();
    let mut from = BTreeMap::new();
    for source in sources {
        let folder = work.join(format!("{}-packages", source.name));
        let lists = Lists::unpack(&file(source, "db"), &file(source, "files"), &folder, arch)?;
        if lists.entries.is_empty() {
            return Err(format!("{arch}: {} has no packages", source.name));
        }
        for name in lists.entries.keys() {
            from.entry(name.clone())
                .or_insert_with(|| source.packages.clone());
        }
        all.add(lists);
    }
    Ok(Snapshot { lists: all, from })
}

/// The packages of the copy that are there with their signatures.
fn whole(place: &Place, objects: &[Object]) -> BTreeSet<String> {
    let names = objects
        .iter()
        .filter_map(|object| object.key.strip_prefix(&place.here)?.strip_prefix('/'));
    let names: BTreeSet<&str> = names.collect();
    let packages = names.iter().filter(|name| is_package(name));
    packages
        .filter(|name| names.contains(format!("{name}.sig").as_str()))
        .map(|name| (*name).to_owned())
        .collect()
}

fn is_package(name: &str) -> bool {
    list::arch_s(name) && name.contains(".pkg.tar.") && !name.ends_with(".sig")
}

/// Compares what is there with what the lists say. What is there never changes, as it may be kept on the way for a year: so
/// if Arch has made a package anew under the same name, the one before stays on the list, as `ours` have it.
fn keep_what_is_there(
    copy: &Copy,
    all: &mut Snapshot,
    ours: &[PathBuf],
    vouched: &BTreeMap<String, Package>,
    there: &mut BTreeSet<String>,
    work: &Path,
) -> Result {
    let (store, place) = (copy.store, &copy.place);
    let mut to_ask = Vec::new();
    let mut others = Vec::new();
    for entry in all.lists.entries.values() {
        let package = &entry.package;
        if !there.contains(&package.file) {
            continue;
        }
        match vouched.get(&package.file) {
            Some(ours) if ours.sha256 == package.sha256 => {}
            Some(_) => others.push(package.clone()),
            // From one that was broken off, or of an older list.
            None => to_ask.push(package.clone()),
        }
    }
    for (n, folder) in ours.iter().enumerate() {
        if others.is_empty() {
            break;
        }
        let before = open(place, copy.arch, folder, &work.join(format!("before-{n}")))?;
        for (name, entry) in before.entries {
            if others.iter().any(|other| other.file == entry.package.file) {
                println!(
                    "::warning::{name}: Arch has made {} anew without giving it another version. The one before stays",
                    entry.package.version
                );
                others.retain(|other| other.file != entry.package.file);
                all.lists.entries.insert(name, entry);
            }
        }
    }

    if let Some(other) = others.first() {
        return Err(format!("{}: no list has it, though one did", other.file));
    }

    let keys: Vec<String> = to_ask
        .iter()
        .map(|package| format!("{}/{}", place.here, package.file))
        .collect();
    let sums = store.sums(&keys)?;
    let wrong: Vec<(&Package, &String)> = to_ask
        .iter()
        .zip(&keys)
        .zip(sums)
        .filter(|((package, _), sum)| sum.as_deref() != Some(&package.sha256))
        .map(|(wrong, _)| wrong)
        .collect();
    if wrong.is_empty() {
        return Ok(());
    }
    let named = copy.named(None)?.named;
    for (package, key) in wrong {
        if named.contains(&package.file) {
            return Err(format!(
                "{} is in the copy with other content than Arch has now, and a list that is kept names it",
                package.file
            ));
        }
        println!(
            "{}: what was fetched before is another one, and no list has it",
            package.file
        );
        copy.delete(&format!("{key}.sig"))?;
        copy.delete(key)?;
        there.remove(&package.file);
    }
    Ok(())
}

#[derive(Default)]
struct Outcome {
    done: Vec<String>,
    unsigned: Vec<String>,
    gone: usize,
    time_is_up: bool,
}

/// Fetches these packages, some at once, each onto the disk, to the store, and off the disk.
fn fetch_all(
    store: &Store,
    upstream: &Upstream,
    place: &Place,
    all: &Snapshot,
    missing: Vec<&Entry>,
    work: &Path,
    end: Option<Instant>,
) -> Result<Outcome> {
    let of = missing.len();
    let queue = Mutex::new(VecDeque::from(missing));
    let outcome = Mutex::new(Outcome::default());
    let failures = Mutex::new(Vec::new());
    let (bytes, count) = (AtomicU64::new(0), AtomicU64::new(0));
    let began = Instant::now();
    let work_on = |worker: usize| {
        let folder = work.join(format!("worker-{worker}"));
        loop {
            if end.is_some_and(|end| Instant::now() >= end) {
                locked(&outcome).time_is_up |= !locked(&queue).is_empty();
                return;
            }
            if locked(&failures).len() > MAX_FAILURES {
                return;
            }
            let Some(entry) = locked(&queue).pop_front() else {
                return;
            };
            let from = &all.from[&entry.package.name];
            let fetched = fetch_one(store, upstream, place, entry, from, &folder);
            // Whatever became of it: there isn't room for many.
            let _ = fs::remove_dir_all(&folder);
            match fetched {
                Ok(Fetched::Done) => {
                    locked(&outcome).done.push(entry.package.file.clone());
                    let size = bytes.fetch_add(entry.size, Relaxed) + entry.size;
                    let n = count.fetch_add(1, Relaxed) + 1;
                    if n.is_multiple_of(100) {
                        let minutes = began.elapsed().as_secs() / 60;
                        println!("{n} of {of}, {} in {minutes} minutes", gb(size));
                    }
                }
                Ok(Fetched::Gone) => locked(&outcome).gone += 1,
                Ok(Fetched::Unsigned) => {
                    locked(&outcome).unsigned.push(entry.package.name.clone());
                }
                Err(e) => locked(&failures).push(format!("{}: {e}", entry.package.file)),
            }
        }
    };
    std::thread::scope(|scope| {
        for worker in 0..WORKERS {
            let work_on = &work_on;
            scope.spawn(move || work_on(worker));
        }
    });
    let failures = failures.into_inner().unwrap_or_default();
    if !failures.is_empty() {
        return Err(format!(
            "some packages couldn't be brought over; what is there stays:\n  {}",
            failures.join("\n  ")
        ));
    }
    Ok(outcome.into_inner().unwrap_or_default())
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn fetch_one(
    store: &Store,
    upstream: &Upstream,
    place: &Place,
    entry: &Entry,
    from: &[String],
    folder: &Path,
) -> Result<Fetched> {
    make_folder(folder)?;
    let package = &entry.package;
    let file = folder.join(&package.file);
    let signature = signature_of(&file);
    let mut found = None;
    for address in from {
        let address = format!("{address}/{}", package.file);
        if Store::fetch(&address, &file)? && sha256(&file)? == package.sha256 {
            found = Some(address);
            break;
        }
    }
    let Some(address) = found else {
        return Ok(Fetched::Gone);
    };
    match &entry.signature {
        Some(text) => {
            let decoded = output_with(tool("base64").arg("--decode"), text.as_bytes())?;
            write(&signature, &decoded.stdout)?;
        }
        None if Store::fetch(&format!("{address}.sig"), &signature)? => {}
        None => return Ok(Fetched::Unsigned),
    }
    if !upstream.check(&file, &signature)? {
        return Ok(Fetched::Unsigned);
    }
    put(store, &place.here, package, &file, &signature)?;
    if !list::plain(&package.file) {
        arrives(store, &format!("{}/{}", place.here, package.file))?;
    }
    Ok(Fetched::Done)
}

/// Puts a package and its signature into a folder of the store.
fn put(store: &Store, folder: &str, package: &Package, file: &Path, signature: &Path) -> Result {
    let key = format!("{folder}/{}", package.file);
    if !store.put_package(&key, file, &package.sha256)?
        && store.sums(std::slice::from_ref(&key))?[0].as_deref() != Some(&package.sha256)
    {
        return Err(format!("{key} is there already with other content"));
    }
    // Another one is as good, as it was checked too.
    store.put(&format!("{key}.sig"), signature, PACKAGE, true)?;
    Ok(())
}

/// Whether pacman gets it, by the name as pacman writes it.
fn arrives(store: &Store, key: &str) -> Result {
    if store.arrive(&[key.to_owned()])?[0] {
        return Ok(());
    }
    Err(format!(
        "{key} was uploaded, but isn't at {}/{key}: does the store take a sign in the name for another?",
        store.public()
    ))
}

// ------------------------------------------------------------------------------------------------------ candidates

/// The time of the last candidate with a new day's Arch.
fn newest(store: &Store, arch: &str, work: &Path) -> Result<Option<String>> {
    let file = work.join("newest-is");
    if !store.get(&format!("{}/newest", candidates(arch)), &file)? {
        return Ok(None);
    }
    let time = String::from_utf8_lossy(&read(&file)?).trim().to_owned();
    match list::plain(&time) {
        true => Ok(Some(time)),
        false => Err("the name of the newest candidate isn't one".into()),
    }
}

/// Fetches a candidate's list into `folder`, and checks that it is ours; None if there is none.
fn candidate_list(
    store: &Store,
    keyring: &Keyring,
    arch: &str,
    id: &str,
    folder: &Path,
) -> Result<Option<BTreeMap<String, Package>>> {
    let place = tested(arch);
    make_folder(folder)?;
    if !list::plain(id)
        || !fetch_list(store, &place, &format!("{}/{id}", candidates(arch)), folder)?
    {
        return Ok(None);
    }
    publish::check_list(keyring, &place, folder)?;
    list::read(&folder.join(place.db())).map(Some)
}

/// Writes the list of Arch's packages into `work` as `fetch` does, but from a list of ours: the tested one, or a candidate.
pub fn base(arch: &str, work: &Path, which: &str) -> Result {
    known_arch(arch)?;
    let store = Store::open()?;
    let keyring = Keyring::open()?;
    let folder = Temporary::large()?;
    let place = tested(arch);
    let there = if which == NAME {
        present(&store, &keyring, &place, &folder.0)?
    } else {
        candidate_list(&store, &keyring, arch, which, &folder.0.join("list"))?
    };
    if there.is_none() {
        return Err(format!("{arch}: there is no list {which}"));
    }
    let mut lists = open(
        &place,
        arch,
        &folder.0.join("list"),
        &folder.0.join("packages"),
    )?;
    lists.split_off(list::ours(arch));
    make_folder(work)?;
    lists.pack(&work.join("arch.db"), &work.join("arch.files"))
}

/// Takes the list in `folder` apart.
fn open(place: &Place, arch: &str, folder: &Path, to: &Path) -> Result<Lists> {
    let [db, _, files, _] = place.files();
    Lists::unpack(&folder.join(db), &folder.join(files), to, arch)
}

/// Puts up a list to be tried: Arch's packages as `fetch` or `base` left them in `work`, and skyarch's, which are those
/// that computers have now, or with `packages` those that were just built. No computer looks there.
pub fn candidate(arch: &str, work: &Path, packages: Option<&Path>) -> Result {
    known_arch(arch)?;
    let store = Store::open()?;
    let keyring = Keyring::open()?;
    let signer = Signer::open()?;
    keyring.warn_of_end(&signer)?;
    let folder = Temporary::large()?;
    let folder = &folder.0;
    let place = tested(arch);

    let old = present(&store, &keyring, &place, folder)?;
    let old = match old {
        Some(_) => {
            let sum = sha256(&folder.join("list").join(place.db()))?;
            let mut arch_s = open(&place, arch, &folder.join("list"), &folder.join("old"))?;
            let ours = arch_s.split_off(list::ours(arch));
            Some((sum, arch_s, ours))
        }
        None => None,
    };
    let (base, old_arch, old_ours) = match old {
        Some((sum, arch_s, ours)) => (Some(sum), Some(arch_s), Some(ours)),
        None => (None, None, None),
    };

    let own = folder.join("own");
    make_folder(&own)?;
    let (ours, new) = match (packages, old_ours) {
        (Some(packages), _) => built(&store, &keyring, &signer, arch, packages, &own)?,
        (None, Some(ours)) => (ours, BTreeMap::new()),
        // The first one: as they are published by themselves.
        (None, None) => {
            let place = Place::own(arch);
            present(&store, &keyring, &place, &own)?
                .ok_or(format!("{arch}: skyarch's packages aren't published yet"))?;
            let ours = open(&place, arch, &own.join("list"), &own.join("packages"))?;
            (ours, BTreeMap::new())
        }
    };
    let ours_files: Vec<Package> = ours.entries.values().map(|e| e.package.clone()).collect();

    let (db, files) = (work.join("arch.db"), work.join("arch.files"));
    let mut todays = Lists::unpack(&db, &files, &folder.join("today"), arch)?;
    // Arch may get a package of the same name. Ours is the one that skyarch was built with.
    todays.split_off(list::ours(arch));
    if let Some(old) = &old_arch {
        compare(arch, old, &todays)?;
    }
    let mut all = ours;
    all.add(todays);

    let id = time("now", TIME)?;
    let to = format!("{}/{id}", candidates(arch));
    let list = folder.join("candidate");
    make_folder(&list)?;
    let [db, db_signature, files, files_signature] = place.files().map(|name| list.join(name));
    all.pack(&db, &files)?;
    signer.sign(&db, &db_signature)?;
    signer.sign(&files, &files_signature)?;
    publish::check_list(&keyring, &place, &list)?;
    let wanted: BTreeMap<String, Package> = all
        .entries
        .iter()
        .map(|(name, entry)| (name.clone(), entry.package.clone()))
        .collect();
    if list::read(&db)? != wanted {
        return Err(format!("{arch}: another list was made than it should be"));
    }

    let beside = bring_ours(&store, &keyring, arch, &ours_files, &new, &to, &own)?;
    for name in place.files() {
        if !store.put(&format!("{to}/{name}"), &list.join(&name), PACKAGE, true)? {
            return Err(format!("{to} is there already"));
        }
    }
    let kind = if packages.is_some() { "release" } else { "day" };
    let about = list.join("about");
    let base = base.as_deref().unwrap_or("none");
    // Who tries it needs to know what isn't with all the others (dev/release/container.sh).
    let beside: String = beside.iter().map(|f| format!("beside {f}\n")).collect();
    write(
        &about,
        format!("base {base}\nkind {kind}\n{beside}").as_bytes(),
    )?;
    store.put(&format!("{to}/about"), &about, PACKAGE, true)?;
    if packages.is_none() {
        write(&about, format!("{id}\n").as_bytes())?;
        store.put(&format!("{}/newest", candidates(arch)), &about, LIST, false)?;
    }
    println!("{arch}: {} packages are to be tried", wanted.len());
    // For the workflow.
    println!("candidate={id}");
    Ok(())
}

/// Packages of skyarch's that aren't out yet, by their files' names: where each is, and its signature.
type New = BTreeMap<String, (PathBuf, PathBuf)>;

/// skyarch's packages with those that were just built, looked at as before every release, and signed.
fn built(
    store: &Store,
    keyring: &Keyring,
    signer: &Signer,
    arch: &str,
    packages: &Path,
    work: &Path,
) -> Result<(Lists, New)> {
    let never = setting("SKYARCH_NEVER").ok();
    let from = packages.join(arch);
    // Nothing is there, if all of it is published already.
    make_folder(&work.join("none"))?;
    let from = if from.is_dir() {
        from
    } else {
        work.join("none")
    };
    let work = work.to_owned();
    let release = publish::look(store, keyring, arch, &from, work, false, never.as_deref())?;
    let mut new = New::new();
    for (package, file) in &release.new {
        // The packages' folder is only to be read.
        let signature = release.work.join(format!("{}.sig", package.file));
        signer.sign(file, &signature)?;
        keyring.check(file, &signature)?;
        new.insert(package.file.clone(), (file.clone(), signature));
    }
    if !release.new.is_empty() {
        publish::make_list(keyring, signer, &release)?;
    }
    let lists = open(
        &Place::own(arch),
        arch,
        &release.work.join("list"),
        &release.work.join("packages"),
    )?;
    Ok((lists, new))
}

/// Puts those of skyarch's packages beside the candidate that the copy doesn't have. They come among the others only
/// with `promote`, so that a build that didn't pass never takes the name of the next.
fn bring_ours(
    store: &Store,
    keyring: &Keyring,
    arch: &str,
    ours: &[Package],
    new: &New,
    to: &str,
    work: &Path,
) -> Result<Vec<String>> {
    let mut beside = Vec::new();
    let keys: Vec<String> = ours
        .iter()
        .map(|package| format!("{}/{}", tested(arch).here, package.file))
        .collect();
    for (package, sum) in ours.iter().zip(store.sums(&keys)?) {
        match sum {
            Some(sum) if sum == package.sha256 => continue,
            Some(_) => {
                return Err(format!(
                    "the copy has {} with other content: a change needs a new version (pkgrel, or a new commit)",
                    package.file
                ));
            }
            None => {}
        }
        let fetched = work.join("published.pkg");
        let (file, signature) = match new.get(&package.file) {
            Some((file, signature)) => (file.clone(), signature.clone()),
            None => {
                let key = format!("{}/{}", Place::own(arch).here, package.file);
                let signature = signature_of(&fetched);
                if !store.get(&key, &fetched)? || !store.get(&format!("{key}.sig"), &signature)? {
                    return Err(format!("{key} isn't there"));
                }
                (fetched, signature)
            }
        };
        check_ours(keyring, package, &file, &signature)?;
        put(store, to, package, &file, &signature)?;
        beside.push(package.file.clone());
    }
    Ok(beside)
}

fn check_ours(keyring: &Keyring, package: &Package, file: &Path, signature: &Path) -> Result {
    if sha256(file)? != package.sha256 {
        return Err(format!(
            "{} has other content than the list says",
            package.file
        ));
    }
    keyring.check(file, signature)
}

/// Says what is new since the tested list, and refuses a list that is older as a whole: a mirror that stands still, or
/// somebody who shows an old list, with old packages whose signatures are good.
fn compare(arch: &str, old: &Lists, new: &Lists) -> Result {
    if new.newest() < old.newest() {
        return Err(format!(
            "{arch}: the newest package of this Arch is older than that of the tested list, so it would be a step back"
        ));
    }
    let mut changed = 0;
    let mut back = Vec::new();
    for (name, entry) in &new.entries {
        let Some(before) = old.entries.get(name) else {
            changed += 1;
            continue;
        };
        let (now, before) = (&entry.package.version, &before.package.version);
        if now != before {
            changed += 1;
            if list::compare(now, before)?.is_lt() {
                back.push(format!("{name} {before} to {now}"));
            }
        }
    }
    println!("{arch}: {changed} packages are new or changed since the tested list");
    if !back.is_empty() {
        // Arch itself does it now and then.
        println!(
            "::warning::{arch}: these go back to an older version: {}",
            back.join(", ")
        );
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------------- the switch

/// Makes a candidate that has passed the tested list. It is one file and its signature, for skyarch's packages and
/// Arch's together, so no computer sees one without the other.
pub fn promote(arch: &str, id: &str) -> Result {
    known_arch(arch)?;
    let store = Store::open()?;
    let keyring = Keyring::open()?;
    let folder = Temporary::large()?;
    let folder = &folder.0;
    let place = tested(arch);
    let from = format!("{}/{id}", candidates(arch));

    let list = candidate_list(&store, &keyring, arch, id, &folder.join("list"))?
        .ok_or_else(|| format!("{arch}: there is no candidate {id}"))?;
    let about = folder.join("about");
    if !store.get(&format!("{from}/about"), &about)? {
        return Err(format!("{from} isn't whole"));
    }
    let about = String::from_utf8_lossy(&read(&about)?).into_owned();
    let of = |key: &str| about.lines().find_map(|line| line.strip_prefix(key));
    let (base, kind) = (of("base ").unwrap_or_default(), of("kind "));

    let now = folder.join("now");
    let before = publish::mended(&store, &keyring, &place, &now)?;
    let is_now = match before {
        None => "none".into(),
        Some(_) => sha256(&now.join("list").join(place.db()))?,
    };
    if is_now == sha256(&folder.join("list").join(place.db()))? {
        println!("{arch}: {id} is the tested list already");
        return Ok(());
    }
    if is_now != base {
        return Err(format!(
            "{arch}: the tested list is another one now than when {id} was made. Make a new candidate, and try that"
        ));
    }
    if kind != Some("release")
        && let Some(why) = why_held(&store, arch, folder)?
    {
        println!(
            "::warning::{arch}: it passed, but the tested list is held: {why}. Actions, What is published, lets it go on"
        );
        return Ok(());
    }

    bring_in(&store, &keyring, &place, &from, &list, folder)?;
    all_there(&store, &place, &list)?;
    as_listed(&store, &place, &list, &before.unwrap_or_default())?;
    publish::put_list(&store, &place, &folder.join("list"))?;
    publish::see_list(&store, &keyring, &place, folder)?;
    println!("{arch}: {id} is the tested list now");
    let copy = Copy {
        store: &store,
        keyring: &keyring,
        arch,
        place,
    };
    if let Err(e) = copy.tidy(id) {
        // The list is out, and the next one tidies up as well.
        println!("::warning::{arch}: nothing old was deleted, or not all of it: {e}");
    }
    Ok(())
}

/// Takes skyarch's packages that lie beside the candidate into the copy.
fn bring_in(
    store: &Store,
    keyring: &Keyring,
    place: &Place,
    from: &str,
    list: &BTreeMap<String, Package>,
    work: &Path,
) -> Result {
    let beside: BTreeSet<String> = store
        .all(&format!("{from}/"))?
        .into_iter()
        .map(|object| object.key)
        .collect();
    let file = work.join("beside.pkg");
    let signature = signature_of(&file);
    for package in list.values() {
        let key = format!("{from}/{}", package.file);
        if !beside.contains(&key) {
            continue;
        }
        if !store.get(&key, &file)? || !store.get(&format!("{key}.sig"), &signature)? {
            return Err(format!("{key} isn't whole"));
        }
        check_ours(keyring, package, &file, &signature)?;
        put(store, &place.here, package, &file, &signature)?;
        arrives(store, &format!("{}/{}", place.here, package.file))?;
    }
    Ok(())
}

/// Whether the copy has every package that the list names.
fn all_there(store: &Store, place: &Place, list: &BTreeMap<String, Package>) -> Result {
    let there = whole(place, &store.all(&format!("{}/", place.here))?);
    let missing: Vec<&str> = list
        .values()
        .map(|package| package.file.as_str())
        .filter(|file| !there.contains(*file))
        .collect();
    match missing.as_slice() {
        [] => Ok(()),
        some => Err(format!(
            "{} packages of the list aren't in the copy, such as {}",
            some.len(),
            some[0]
        )),
    }
}

/// Whether the packages that are new since the list `before` are in the copy with the content that this list says: another
/// run may have fetched one again meanwhile, that Arch has made anew under the same version.
fn as_listed(
    store: &Store,
    place: &Place,
    list: &BTreeMap<String, Package>,
    before: &BTreeMap<String, Package>,
) -> Result {
    let new: Vec<&Package> = list
        .iter()
        .filter(|(name, package)| before.get(*name) != Some(package))
        .map(|(_, package)| package)
        .collect();
    let keys: Vec<String> = new
        .iter()
        .map(|package| format!("{}/{}", place.here, package.file))
        .collect();
    let sums = store.sums(&keys)?;
    match new
        .iter()
        .zip(sums)
        .find(|(package, sum)| sum.as_deref() != Some(&package.sha256))
    {
        None => Ok(()),
        Some((package, _)) => Err(format!(
            "{} is in the copy with other content than the list says. Make a new candidate, and try that",
            package.file
        )),
    }
}

// ------------------------------------------------------------------------------------------------------- tidying up

/// What the lists name, and which lists can go.
struct Named {
    named: BTreeSet<String>,
    /// Files of old lists and candidates.
    old: Vec<String>,
}

impl Copy<'_> {
    /// The one way in which something of the copy is deleted: only what is in its own folders for this kind of computer.
    fn delete(&self, key: &str) -> Result {
        if !of_the_copy(self.arch, key) {
            return Err(format!("{key} isn't the copy's to delete"));
        }
        self.store.delete(key)
    }

    /// Reads every list that computers may still go by, that can be gone back to or that is to be tried, with the
    /// candidate `id`. If one of them can't be read, nobody knows what it names, and this fails.
    fn named(&self, id: Option<&str>) -> Result<Named> {
        let (store, place) = (self.store, &self.place);
        let work = Temporary::large()?;
        let saved = store.all(&format!("{}/", place.saved))?;
        let (kept, old) = publish::split(&saved_lists(place, &saved), &time(KEEP, TIME)?);
        let tried_in = Place {
            saved: candidates(self.arch),
            ..place.clone()
        };
        let tried = store.all(&format!("{}/", tried_in.saved))?;
        let newest = newest(store, self.arch, &work.0)?;
        let before = time(KEEP_CANDIDATES, TIME)?;
        let (stay, gone): (Vec<String>, Vec<String>) = saved_lists(&tried_in, &tried)
            .into_iter()
            .partition(|time| {
                *time >= before || Some(time.as_str()) == id || Some(time) == newest.as_ref()
            });

        let mut named = BTreeSet::new();
        if let Some(now) = present(store, self.keyring, place, &work.0.join("now"))? {
            name_all(&mut named, now);
        }
        let file = work.0.join("kept.db");
        for time in &kept {
            let key = format!("{}/{time}/{}", place.saved, place.db());
            if !store.get(&key, &file)? {
                return Err(format!("{key} isn't there, so nobody knows what it names"));
            }
            name_all(&mut named, list::read(&file)?);
        }
        for time in &stay {
            let key = format!("{}/{time}/{}", tried_in.saved, place.db());
            // One that was broken off before it had a list names nothing.
            if store.get(&key, &file)? {
                name_all(&mut named, list::read(&file)?);
            }
        }
        let folders: Vec<String> = old
            .iter()
            .map(|time| format!("{}/{time}/", place.saved))
            .chain(
                gone.iter()
                    .map(|time| format!("{}/{time}/", tried_in.saved)),
            )
            .collect();
        let old = saved
            .into_iter()
            .chain(tried)
            .map(|object| object.key)
            .filter(|key| folders.iter().any(|old| key.starts_with(old)))
            .collect();
        Ok(Named { named, old })
    }

    /// What no list needs any more: lists that are older than some weeks, and what only they named. `id` is a candidate
    /// that stays, as others do that are young.
    fn superfluous(&self, id: Option<&str>) -> Result<Superfluous> {
        let there = self.store.all(&format!("{}/", self.place.here))?;
        let Named { named, old } = self.named(id)?;
        if named.is_empty() {
            return Err("there is no list".into());
        }
        let before = time(KEEP, "%Y-%m-%dT%H:%M:%S")?;
        let (packages, of) = unnamed(&self.place, &there, &named, &before);
        Ok(Superfluous {
            lists: old,
            packages,
            of,
        })
    }

    /// Deletes that after a promotion, unless it is so much that something may be wrong with the lists.
    fn tidy(&self, id: &str) -> Result {
        let old = self.superfluous(Some(id))?;
        if old.is_too_much() {
            return Err(format!(
                "{} of {} files of packages would go. That is right after months without a new list, and else it isn't: \
                 look at it by hand (`arch tidy {}`; docs/arch-copy.md)",
                old.packages.len(),
                old.of,
                self.arch
            ));
        }
        self.delete_all(&old)
    }

    fn delete_all(&self, old: &Superfluous) -> Result {
        // The packages last: a list never names what is gone.
        for key in old.keys() {
            self.delete(key)?;
        }
        println!(
            "{}: {} files that no list needs any more are deleted",
            self.arch,
            old.keys().count()
        );
        Ok(())
    }
}

/// What can go.
struct Superfluous {
    /// Files of old lists and candidates.
    lists: Vec<String>,
    /// Packages and their signatures.
    packages: Vec<String>,
    /// How many of those there are in all.
    of: usize,
}

impl Superfluous {
    fn is_too_much(&self) -> bool {
        self.packages.len() * 3 > self.of
    }

    fn keys(&self) -> impl Iterator<Item = &String> {
        self.lists.iter().chain(&self.packages)
    }
}

/// Whether this is a package of the copy or a file of a candidate or of an old list. Not the tested list itself.
fn of_the_copy(arch: &str, key: &str) -> bool {
    let place = tested(arch);
    let parts = |folder: &str| {
        let rest = key.strip_prefix(folder)?.strip_prefix('/')?;
        Some(rest.split('/').map(str::to_owned).collect::<Vec<_>>())
    };
    let is_time = |name: &str| list::plain(name) && name.starts_with(|c: char| c.is_ascii_digit());
    if let Some(name) = parts(&place.here) {
        let [name] = name.as_slice() else {
            return false;
        };
        return is_package(name.strip_suffix(".sig").unwrap_or(name));
    }
    let of_a_time = parts(&place.saved).or_else(|| parts(&candidates(arch)));
    matches!(of_a_time.as_deref(), Some([time, name]) if is_time(time) && list::arch_s(name))
}

/// Which files are named by lists: with each package goes its signature.
fn name_all(named: &mut BTreeSet<String>, list: BTreeMap<String, Package>) {
    for package in list.into_values() {
        named.insert(format!("{}.sig", package.file));
        named.insert(package.file);
    }
}

/// The packages that no list names and that are older than `before`, and how many there are in all.
fn unnamed(
    place: &Place,
    there: &[Object],
    named: &BTreeSet<String>,
    before: &str,
) -> (Vec<String>, usize) {
    let packages = there.iter().filter(|object| {
        let name = object.key.strip_prefix(&place.here);
        let name = name.and_then(|name| name.strip_prefix('/'));
        name.is_some_and(|name| is_package(name.strip_suffix(".sig").unwrap_or(name)))
    });
    let (mut all, mut old) = (0, Vec::new());
    for object in packages {
        all += 1;
        let name = object.key.rsplit('/').next().unwrap_or_default();
        if !named.contains(name) && object.time.as_str() < before {
            old.push(object.key.clone());
        }
    }
    (old, all)
}

// ------------------------------------------------------------------------------------------------------- by hand

/// Why the tested list is held, if it is.
fn why_held(store: &Store, arch: &str, work: &Path) -> Result<Option<String>> {
    let file = work.join("held");
    if !store.get(&held(arch), &file)? {
        return Ok(None);
    }
    let why = String::from_utf8_lossy(&read(&file)?).trim().to_owned();
    Ok(Some(why))
}

/// From now on no new day's list is taken, until `go_on`. Releases still are.
pub fn hold(arch: &str, why: &str) -> Result {
    known_arch(arch)?;
    let why = why.trim();
    if why.is_empty() || why.contains(char::is_control) {
        return Err("say why, in a line".into());
    }
    let store = Store::open()?;
    let folder = Temporary::new()?;
    let file = folder.0.join("held");
    write(&file, format!("{why}\n").as_bytes())?;
    store.put(&held(arch), &file, LIST, false)?;
    println!("{arch}: the tested list is held");
    Ok(())
}

pub fn go_on(arch: &str) -> Result {
    known_arch(arch)?;
    Store::open()?.delete(&held(arch))?;
    println!("{arch}: the next list that passes is taken");
    Ok(())
}

/// Says which tested lists there were, and how things stand.
pub fn lists(arch: &str) -> Result {
    known_arch(arch)?;
    let store = Store::open()?;
    let work = Temporary::large()?;
    let file = work.0.join("list");
    let place = tested(arch);
    for time in saved_lists(&place, &store.all(&format!("{}/", place.saved))?) {
        if store.get(&format!("{}/{time}/{}", place.saved, place.db()), &file)? {
            let list = list::read(&file)?;
            let some = [
                "skyarch-git",
                "hyprland-skyarch",
                "linux",
                "linux-asahi",
                "mesa",
            ];
            let some = some.iter().filter_map(|name| list.get(*name));
            let some: Vec<String> = some.map(|p| format!("{} {}", p.name, p.version)).collect();
            println!("{time}  {} packages: {}", list.len(), some.join(", "));
        }
    }
    if let Some(newest) = newest(&store, arch, &work.0)? {
        println!("The last candidate with a new day's Arch: {newest}");
    }
    if let Some(why) = why_held(&store, arch, &work.0)? {
        println!("Held: {why}");
    }
    Ok(())
}

/// Says what tidying up would delete; and with that number of files, as a person has read it there, deletes it, however
/// much it is. What a list names stays also then.
pub fn tidy(arch: &str, count: Option<&str>) -> Result {
    known_arch(arch)?;
    let store = Store::open()?;
    let keyring = Keyring::open()?;
    let work = Temporary::large()?;
    let place = tested(arch);
    let there = match count {
        Some(_) => publish::mended(&store, &keyring, &place, &work.0)?,
        None => present(&store, &keyring, &place, &work.0)?,
    };
    if there.is_none() {
        return Err(format!("there is no tested list for {arch}"));
    }
    let copy = Copy {
        store: &store,
        keyring: &keyring,
        arch,
        place,
    };
    let old = copy.superfluous(None)?;
    let files = old.keys().count();
    if let Some(count) = count {
        if count != files.to_string() {
            return Err(format!(
                "it is {files} files now, not {count}: look at them again"
            ));
        }
        return copy.delete_all(&old);
    }
    for key in old.keys().filter(|key| !key.ends_with(".sig")) {
        println!("{key}");
    }
    println!(
        "{arch}: {files} files would go, {} of the {} of packages, with their signatures. No list needs them.{}",
        old.packages.len(),
        old.of,
        match old.is_too_much() {
            true => " It is more than a third, so it doesn't happen by itself.",
            false => "",
        }
    );
    println!("To delete them: arch tidy {arch} {files}");
    Ok(())
}

/// Makes an earlier tested list the present one again, and holds it: else the next day would take it away.
pub fn back(arch: &str, to: &str) -> Result {
    known_arch(arch)?;
    let store = Store::open()?;
    let keyring = Keyring::open()?;
    let work = Temporary::large()?;
    let place = tested(arch);
    let folder = work.0.join("list");
    make_folder(&folder)?;
    if !list::plain(to) || !fetch_list(&store, &place, &format!("{}/{to}", place.saved), &folder)? {
        return Err(format!(
            "there was no tested list at {to}: `arch lists {arch}` says which there are"
        ));
    }
    publish::check_list(&keyring, &place, &folder)?;
    all_there(&store, &place, &list::read(&folder.join(place.db()))?)?;
    hold(arch, &format!("it is that of {to} again"))?;
    publish::put_list(&store, &place, &folder)?;
    publish::see_list(&store, &keyring, &place, &work.0)?;
    println!("{arch}: the tested list is that of {to} again");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(key: &str, time: &str) -> Object {
        Object {
            key: key.into(),
            time: time.into(),
        }
    }

    #[test]
    fn only_the_copys_own_is_ever_deleted() {
        for key in [
            "arch/x86_64/bash-5.3-1-x86_64.pkg.tar.zst",
            "arch/x86_64/gtk+-1:2.0-1-any.pkg.tar.xz.sig",
            "arch/lists/x86_64/20261225T100000Z/tested.db",
            "arch/candidates/x86_64/20261225T100000Z/skyarch-git-1-1-x86_64.pkg.tar.zst",
        ] {
            assert!(of_the_copy("x86_64", key), "{key}");
            assert!(!of_the_copy("aarch64", key), "{key}");
        }
        for key in [
            // skyarch's own packages, lists and images.
            "x86_64/skyarch-git-1-1-x86_64.pkg.tar.zst",
            "x86_64/skyarch.db",
            "lists/x86_64/20261225T100000Z/skyarch.db",
            "downloads/pc/skyarch-pc-0.0.1.iso",
            "wait.json",
            // What computers read, and what the workflows go by.
            "arch/x86_64/tested.db",
            "arch/x86_64/tested.db.sig",
            "arch/candidates/x86_64/newest",
            "arch/held/x86_64",
            // Ways out.
            "arch/x86_64/../../x86_64/a-1-1-any.pkg.tar.zst",
            "arch/x86_64/a/b-1-1-any.pkg.tar.zst",
            "arch/x86_64/",
            "arch/x86_64",
            "",
        ] {
            assert!(!of_the_copy("x86_64", key), "{key}");
        }
    }

    #[test]
    fn what_a_list_names_or_is_young_stays() {
        let place = tested("x86_64");
        let there = [
            object(
                "arch/x86_64/a-1-1-any.pkg.tar.zst",
                "2026-01-01T00:00:00.000Z",
            ),
            object(
                "arch/x86_64/a-1-1-any.pkg.tar.zst.sig",
                "2026-01-01T00:00:00.000Z",
            ),
            object(
                "arch/x86_64/a-2-1-any.pkg.tar.zst",
                "2026-01-01T00:00:00.000Z",
            ),
            object(
                "arch/x86_64/a-3-1-any.pkg.tar.zst",
                "2026-12-24T00:00:00.000Z",
            ),
            object("arch/x86_64/tested.db", "2026-01-01T00:00:00.000Z"),
        ];
        let package = |version: &str| Package {
            name: "a".into(),
            version: version.into(),
            file: format!("a-{version}-any.pkg.tar.zst"),
            sha256: String::new(),
        };
        let mut named = BTreeSet::new();
        name_all(&mut named, BTreeMap::from([("a".into(), package("1-1"))]));
        let gone = |named: &BTreeSet<String>| {
            let (packages, of) = unnamed(&place, &there, named, "2026-12-01T00:00:00");
            let lists = vec![];
            Superfluous {
                lists,
                packages,
                of,
            }
        };
        let old = gone(&named);
        assert_eq!(old.packages, ["arch/x86_64/a-2-1-any.pkg.tar.zst"]);
        assert!(!old.is_too_much());
        // With empty lists nearly all would go.
        let old = gone(&BTreeSet::new());
        assert_eq!((old.packages.len(), old.of), (3, 4));
        assert!(old.is_too_much());
    }

    #[test]
    fn a_package_is_there_with_its_signature_only() {
        let place = tested("aarch64");
        let there = [
            object("arch/aarch64/a-1-1-any.pkg.tar.xz", ""),
            object("arch/aarch64/a-1-1-any.pkg.tar.xz.sig", ""),
            object("arch/aarch64/b-1-1-any.pkg.tar.xz", ""),
            object("arch/aarch64/tested.db", ""),
            object("arch/aarch64/tested.db.sig", ""),
        ];
        assert_eq!(
            whole(&place, &there).into_iter().collect::<Vec<_>>(),
            ["a-1-1-any.pkg.tar.xz"]
        );
    }
}
