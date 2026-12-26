//! A release: packages first and the list last, so that the list never names what isn't there.
//!
//! ```text
//! x86_64/skyarch.db .db.sig .files .files.sig     the list
//! x86_64/<package>.pkg.tar.zst  …zst.sig          never overwritten, kept some weeks after the list has a newer one
//! lists/x86_64/20261225T100000Z/skyarch.db …      every list there was, to go back to
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread::sleep;
use std::time::Duration;

use crate::list::{self, Package};
use crate::sign::{Keyring, Signer, signature_of};
use crate::store::{LIST, Object, PACKAGE, Store};
use crate::{
    ARCHES, Result, Temporary, at, known_arch, make_folder, printed, read, setting, sha256, time,
    tool,
};

/// The files of a list: the packages, and which files they have (`pacman -F`), each with its signature.
const FILES: [&str; 4] = [
    "skyarch.db",
    "skyarch.db.sig",
    "skyarch.files",
    "skyarch.files.sig",
];

/// How long a package stays after no list has it any more: a computer may have an older list until it looks again.
const KEEP: &str = "28 days ago";

/// What one kind of computer gets.
struct Release<'a> {
    arch: &'a str,
    /// A folder to work in.
    work: PathBuf,
    /// The packages that aren't out yet, with where they are.
    new: Vec<(Package, PathBuf)>,
    /// Whether there is a list.
    listed: bool,
}

/// Publishes what is in `from`, which has a folder for each kind of computer.
pub fn publish(from: &Path, new_list: bool) -> Result {
    let store = Store::open()?;
    let keyring = Keyring::open()?;
    let work = Temporary::new()?;
    let never = setting("SKYARCH_NEVER").ok();

    // Everything is looked at before anything is uploaded.
    let mut releases = Vec::new();
    for arch in ARCHES {
        let from = from.join(arch);
        if from.is_dir() {
            let work = work.0.join(arch);
            make_folder(&work)?;
            releases.push(look(
                &store,
                &keyring,
                arch,
                &from,
                work,
                new_list,
                never.as_deref(),
            )?);
        }
    }
    if releases.is_empty() {
        return Err(format!(
            "{} has nothing for any of {ARCHES:?}: either all is published already, or the build made nothing",
            from.display()
        ));
    }
    let signer = Signer::open()?;
    keyring.warn_of_end(&signer)?;

    releases.retain(|release| {
        if release.new.is_empty() {
            println!("{}: everything is published already", release.arch);
        }
        !release.new.is_empty()
    });
    for release in &releases {
        upload(&store, &keyring, &signer, release)?;
        make_list(&keyring, &signer, release)?;
    }
    // By the public address, and before the list says that they are there.
    for release in &releases {
        fetch_packages(&store, &keyring, release)?;
    }
    for release in &releases {
        put_list(&store, release.arch, &release.work.join("list"))?;
        see_list(&store, &keyring, release.arch, &release.work)?;
        println!("{}: published", release.arch);
    }
    for release in &releases {
        if let Err(e) = tidy(&store, release.arch, &release.work) {
            // The release is out, and the next one tidies up as well.
            println!(
                "::warning::{}: old packages weren't tidied up: {e}",
                release.arch
            );
        }
    }
    Ok(())
}

/// Reads the packages and compares them with the present list.
fn look<'a>(
    store: &Store,
    keyring: &Keyring,
    arch: &'a str,
    from: &Path,
    work: PathBuf,
    new_list: bool,
    never: Option<&str>,
) -> Result<Release<'a>> {
    let old = present(store, keyring, arch, &work)?;
    if old.is_none() && !new_list {
        return Err(format!(
            "{arch}: there is no list yet. If this is its first release, say so (--new-list); if not, the address or \
             the bucket is wrong"
        ));
    }
    let listed = old.is_some();
    let old = old.unwrap_or_default();
    let mut new = Vec::new();
    let mut seen = BTreeSet::new();
    for file in fs::read_dir(from).map_err(|e| at(from, e))? {
        let file = file.map_err(|e| at(from, e))?.path();
        if !file.to_string_lossy().ends_with(".pkg.tar.zst") {
            continue;
        }
        let package = Package::read(&file, arch)?;
        if !list::ours(arch).contains(&package.name.as_str()) {
            return Err(format!("{} isn't one of ours for {arch}", package.name));
        }
        if !seen.insert(package.name.clone()) {
            return Err(format!("{} is there twice", package.name));
        }
        if let Some(never) = never
            && has_one_of(&file, never)?
        {
            // Not which word: this may be read by others.
            return Err(format!(
                "{} has a word of SKYARCH_NEVER in it",
                package.file
            ));
        }
        if list::is_new(old.get(&package.name), &package)? {
            println!("{arch}: {} {}", package.name, package.version);
            new.push((package, file));
        }
    }
    let missing: Vec<&str> = list::ours(arch)
        .iter()
        .copied()
        .filter(|name| !seen.contains(*name) && !old.contains_key(*name))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "{arch}: neither built nor published: {}",
            missing.join(", ")
        ));
    }
    Ok(Release {
        arch,
        work,
        new,
        listed,
    })
}

/// The present list, into `work`/list, by its signature. One whose upload was broken off is made whole first.
fn present(
    store: &Store,
    keyring: &Keyring,
    arch: &str,
    work: &Path,
) -> Result<Option<BTreeMap<String, Package>>> {
    let folder = work.join("list");
    make_folder(&folder)?;
    if !fetch_list(store, arch, &folder)? {
        // Broken off in the very first one, there may be some of the four.
        let there = store.all(&format!("{arch}/skyarch."))?;
        if there.is_empty() {
            return Ok(None);
        }
    }
    if check_list(keyring, &folder).is_err() {
        let whole = half_way(store, keyring, arch, &folder, &work.join("saved"))?
            .ok_or_else(|| format!("{arch}: the list isn't signed by us"))?;
        println!("{arch}: the last upload was broken off, and is finished now");
        swap(store, arch, &whole)?;
        for name in FILES {
            fs::copy(whole.join(name), folder.join(name)).map_err(|e| at(&folder, e))?;
        }
    }
    list::read(&folder.join("skyarch.db")).map(Some)
}

/// The list that was on its way when an upload was broken off, if that is what the present one, in `folder`, looks like:
/// each list is saved whole before it takes the place of the last, so what is there is all of saved ones, and some of it
/// of the newest. Anything else is somebody else's doing.
fn half_way(
    store: &Store,
    keyring: &Keyring,
    arch: &str,
    folder: &Path,
    work: &Path,
) -> Result<Option<PathBuf>> {
    let mut saved = Vec::new();
    for time in saved_lists(&store.all(&format!("lists/{arch}/"))?) {
        let to = work.join(&time);
        make_folder(&to)?;
        // One that is broken off itself never got further.
        if fetch_list(store, &format!("lists/{arch}/{time}"), &to)? {
            saved.push(to);
        }
    }
    let Some(newest) = saved.last() else {
        return Ok(None);
    };
    let there = FILES.iter().filter(|name| folder.join(name).is_file());
    let there: Vec<(&str, Vec<u8>)> = there
        .map(|name| Ok((*name, read(&folder.join(name))?)))
        .collect::<Result<_>>()?;
    let is_in = |list: &Path, (name, content): &(&str, Vec<u8>)| {
        read(&list.join(name)).is_ok_and(|saved| saved == *content)
    };
    let ours = there
        .iter()
        .all(|file| saved.iter().any(|list| is_in(list, file)));
    let on_its_way = there.iter().any(|file| is_in(newest, file));
    let whole = ours && on_its_way && check_list(keyring, newest).is_ok();
    Ok(whole.then(|| newest.clone()))
}

/// Fetches the four files of a list from the folder `from` of the store; false if one of them isn't there.
fn fetch_list(store: &Store, from: &str, to: &Path) -> Result<bool> {
    let mut all = true;
    for name in FILES {
        let file = to.join(name);
        if !store.get(&format!("{from}/{name}"), &file)? {
            all = false;
            // The answer that there is none.
            let _ = fs::remove_file(&file);
        }
    }
    Ok(all)
}

fn check_list(keyring: &Keyring, folder: &Path) -> Result {
    for name in ["skyarch.db", "skyarch.files"] {
        let file = folder.join(name);
        keyring.check(&file, &signature_of(&file))?;
    }
    Ok(())
}

/// Signs the new packages and uploads them.
fn upload(store: &Store, keyring: &Keyring, signer: &Signer, release: &Release) -> Result {
    let there = release.work.join("there");
    let signature = release.work.join("signature");
    for (package, file) in &release.new {
        let key = format!("{}/{}", release.arch, package.file);
        if !store.put(&key, file, PACKAGE, true)? {
            // From a release that was broken off, and tried again.
            if !store.get(&key, &there)? || sha256(&there)? != package.sha256 {
                return Err(format!(
                    "{key} is there already with other content, though no list has it: run the publishing of that \
                     release again, or give this one a new version (pkgrel, or a new commit)"
                ));
            }
        }
        signer.sign(file, &signature)?;
        keyring.check(file, &signature)?;
        let key = format!("{key}.sig");
        if !store.put(&key, &signature, PACKAGE, true)? {
            // Another one each time, so the one that is there stays.
            store.get(&key, &signature)?;
            keyring.check(file, &signature)?;
        }
    }
    Ok(())
}

/// Adds the new packages to the list in `work`/list, and signs it.
fn make_list(keyring: &Keyring, signer: &Signer, release: &Release) -> Result {
    let folder = release.work.join("list");
    // repo-add goes by such names.
    let list = folder.join("skyarch.db.tar.zst");
    let files = folder.join("skyarch.files.tar.zst");
    if release.listed {
        fs::rename(folder.join("skyarch.db"), &list).map_err(|e| at(&list, e))?;
        fs::rename(folder.join("skyarch.files"), &files).map_err(|e| at(&files, e))?;
    }
    let before = if release.listed {
        list::read(&list)?
    } else {
        BTreeMap::new()
    };
    printed(
        tool("repo-add")
            .args(["--quiet", "--nocolor"])
            .arg(&list)
            .args(release.new.iter().map(|(_, file)| file)),
    )?;
    for (made, name) in [(&list, "skyarch.db"), (&files, "skyarch.files")] {
        let to = folder.join(name);
        // It made links of these names.
        let _ = fs::remove_file(&to);
        fs::rename(made, &to).map_err(|e| at(&to, e))?;
        let _ = fs::remove_file(signature_of(&to));
        signer.sign(&to, &signature_of(&to))?;
    }
    check_list(keyring, &folder)?;

    let mut wanted = before;
    wanted.extend(
        release
            .new
            .iter()
            .map(|(package, _)| (package.name.clone(), package.clone())),
    );
    if list::read(&folder.join("skyarch.db"))? != wanted {
        return Err(format!(
            "{}: repo-add made another list than it should",
            release.arch
        ));
    }
    Ok(())
}

/// Fetches every package of the new list by the public address, and checks it.
fn fetch_packages(store: &Store, keyring: &Keyring, release: &Release) -> Result {
    let list = list::read(&release.work.join("list/skyarch.db"))?;
    let file = release.work.join("fetched");
    let signature = signature_of(&file);
    for package in list.values() {
        let key = format!("{}/{}", release.arch, package.file);
        for (key, to) in [(key.clone(), &file), (format!("{key}.sig"), &signature)] {
            if !store.get_public(&key, to)? {
                return Err(format!(
                    "{}/{key} isn't there: is it the address of this bucket? The list is still the old one",
                    store.public()
                ));
            }
        }
        if sha256(&file)? != package.sha256 {
            return Err(format!("{key} arrives with other content"));
        }
        keyring.check(&file, &signature)?;
    }
    println!(
        "{}: {} packages arrive as they should",
        release.arch,
        list.len()
    );
    Ok(())
}

/// Saves the list in `folder` under the present time, and makes it the one that computers get.
fn put_list(store: &Store, arch: &str, folder: &Path) -> Result {
    // Never two in one place, should one follow another within the second.
    while !save(store, arch, folder)? {
        sleep(Duration::from_secs(1));
    }
    swap(store, arch, folder)
}

/// Saves a list whole; false if there is one of this very time.
fn save(store: &Store, arch: &str, folder: &Path) -> Result<bool> {
    let now = time("now", "%Y%m%dT%H%M%SZ")?;
    for name in FILES {
        let key = format!("lists/{arch}/{now}/{name}");
        if !store.put(&key, &folder.join(name), PACKAGE, true)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The one step that computers see. All four at the same moment: pacman takes no list whose signature is another's.
fn swap(store: &Store, arch: &str, folder: &Path) -> Result {
    let paths = FILES.map(|name| (format!("{arch}/{name}"), folder.join(name)));
    let files: Vec<(String, &Path)> = paths
        .iter()
        .map(|(key, path)| (key.clone(), path.as_path()))
        .collect();
    store.put_together(&files, LIST)
}

/// Whether everybody gets the list that was put there.
fn see_list(store: &Store, keyring: &Keyring, arch: &str, work: &Path) -> Result {
    let folder = work.join("public");
    make_folder(&folder)?;
    let mut tries = 0;
    loop {
        let mut same = true;
        for name in FILES {
            let to = folder.join(name);
            same &= store.get_public(&format!("{arch}/{name}"), &to)?
                && read(&to)? == read(&work.join("list").join(name))?;
        }
        if same {
            return check_list(keyring, &folder);
        }
        tries += 1;
        if tries == 10 {
            return Err(format!(
                "{}/{arch} still gives another list than the new one: does something on the way keep it, such as a \
                 cache rule?",
                store.public()
            ));
        }
        sleep(Duration::from_secs(3));
    }
}

/// Deletes what no computer asks for any more.
fn tidy(store: &Store, arch: &str, work: &Path) -> Result {
    let there = store.all(&format!("{arch}/"))?;
    let lists = store.all(&format!("lists/{arch}/"))?;
    let before = time(KEEP, "%Y-%m-%dT%H:%M:%S")?;
    let (kept, mut old) = split(&saved_lists(&lists), &time(KEEP, "%Y%m%dT%H%M%SZ")?);
    // From here on they are prefixes of names.
    old.iter_mut()
        .for_each(|time| *time = format!("lists/{arch}/{time}/"));

    let mut named: BTreeSet<String> = FILES.map(str::to_owned).into();
    let mut name_all = |list: &Path| {
        list::read(list).map(|list| {
            for package in list.into_values() {
                named.insert(format!("{}.sig", package.file));
                named.insert(package.file);
            }
        })
    };
    name_all(&work.join("list/skyarch.db"))?;
    let file = work.join("kept.db");
    for time in kept {
        if store.get(&format!("lists/{arch}/{time}/skyarch.db"), &file)? {
            name_all(&file)?;
        }
    }
    let unnamed = there.iter().filter(|object| {
        let name = object.key.rsplit('/').next().unwrap_or_default();
        !named.contains(name) && object.time < before
    });
    let of_old = lists
        .iter()
        .filter(|object| old.iter().any(|old| object.key.starts_with(old)));
    for object in unnamed.chain(of_old) {
        println!("{} is deleted: no longer needed", object.key);
        store.delete(&object.key)?;
    }
    Ok(())
}

/// The times of the saved lists, the oldest first.
fn saved_lists(objects: &[Object]) -> Vec<String> {
    let times: BTreeSet<&str> = objects
        .iter()
        .filter_map(|object| object.key.split('/').nth(2))
        .collect();
    times.into_iter().map(str::to_owned).collect()
}

/// Which lists were the present one since `before`, and which weren't: each was until the next one came.
fn split(times: &[String], before: &str) -> (Vec<String>, Vec<String>) {
    let over = times
        .iter()
        .skip(1)
        .take_while(|next| next.as_str() < before)
        .count();
    let (old, kept) = times.split_at(over);
    (kept.to_vec(), old.to_vec())
}

/// Says which lists there were.
pub fn lists(arch: &str) -> Result {
    known_arch(arch)?;
    let store = Store::open()?;
    let work = Temporary::new()?;
    let file = work.0.join("list");
    for time in saved_lists(&store.all(&format!("lists/{arch}/"))?) {
        if store.get(&format!("lists/{arch}/{time}/skyarch.db"), &file)? {
            let all: Vec<String> = list::read(&file)?
                .into_values()
                .map(|package| format!("{} {}", package.name, package.version))
                .collect();
            println!("{time}  {}", all.join(", "));
        }
    }
    Ok(())
}

/// Makes an earlier list the present one again.
pub fn back(arch: &str, to: &str) -> Result {
    known_arch(arch)?;
    let store = Store::open()?;
    let keyring = Keyring::open()?;
    let work = Temporary::new()?;
    let folder = work.0.join("list");
    make_folder(&folder)?;
    if !list::plain(to) || !fetch_list(&store, &format!("lists/{arch}/{to}"), &folder)? {
        return Err(format!(
            "there was no list at {to}: `lists {arch}` says which there are"
        ));
    }
    check_list(&keyring, &folder)?;
    let release = Release {
        arch,
        work: work.0.clone(),
        new: Vec::new(),
        listed: true,
    };
    fetch_packages(&store, &keyring, &release)?;
    put_list(&store, arch, &folder)?;
    see_list(&store, &keyring, arch, &work.0)?;
    println!("{arch}: the list is that of {to} again");
    Ok(())
}

/// Whether a package has one of these words in it, which have spaces between them.
fn has_one_of(package: &Path, words: &str) -> Result<bool> {
    for word in words.split_whitespace() {
        if names(package, word)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a package has this word in it, in what it says of itself or in a file.
fn names(package: &Path, word: &str) -> Result<bool> {
    let mut tar = tool("bsdtar")
        .arg("-xOf")
        .arg(package)
        .stdout(Stdio::piped())
        // It complains when nobody listens to the rest.
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("bsdtar: {e}"))?;
    let mut output = tar.stdout.take().ok_or("bsdtar has no stdout")?;
    let found = has(&mut output, word).map_err(|e| at(package, e));
    // It may still be writing when something was found.
    drop(output);
    let status = tar.wait().map_err(|e| format!("bsdtar: {e}"))?;
    match found {
        Ok(false) if !status.success() => Err(format!("{}: bsdtar: {status}", package.display())),
        found => found,
    }
}

/// In capitals or not.
fn has(stream: &mut impl Read, word: &str) -> std::io::Result<bool> {
    let word = word.to_ascii_lowercase().into_bytes();
    let mut window: Vec<u8> = Vec::new();
    let mut part = vec![0; 1 << 20];
    loop {
        let n = stream.read(&mut part)?;
        if n == 0 {
            return Ok(false);
        }
        window.extend(part[..n].iter().map(u8::to_ascii_lowercase));
        let mut starts = window.windows(word.len());
        if starts.any(|bytes| bytes[0] == word[0] && bytes == word) {
            return Ok(true);
        }
        // What could be the beginning of it.
        let keep = window.len().min(word.len() - 1);
        window.drain(..window.len() - keep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_kept_as_long_as_it_was_the_present_one_lately() {
        let times = ["1", "2", "5", "8"].map(str::to_owned);
        let split = |before| {
            let (kept, old) = split(&times, before);
            (kept.join(""), old.join(""))
        };
        let as_text = |kept: &str, old: &str| (kept.to_owned(), old.to_owned());
        assert_eq!(split("0"), as_text("1258", ""));
        // 2 was the present one until 5.
        assert_eq!(split("4"), as_text("258", "1"));
        assert_eq!(split("6"), as_text("58", "12"));
        // The last one stays, however old it is.
        assert_eq!(split("9"), as_text("8", "125"));
        assert_eq!(super::split(&[], "9"), (vec![], vec![]));
    }

    #[test]
    fn saved_lists_are_found_by_their_times() {
        let object = |key: &str| Object {
            key: key.into(),
            time: String::new(),
        };
        let objects = [
            object("lists/x86_64/20261226T100000Z/skyarch.db"),
            object("lists/x86_64/20261225T100000Z/skyarch.db"),
            object("lists/x86_64/20261225T100000Z/skyarch.db.sig"),
        ];
        assert_eq!(
            saved_lists(&objects),
            ["20261225T100000Z", "20261226T100000Z"]
        );
    }

    #[test]
    fn a_word_is_found_in_any_case_and_across_reads() {
        struct Slowly<'a>(&'a [u8]);
        impl Read for Slowly<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.len().min(3);
                buffer[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        let has = |text: &str| has(&mut Slowly(text.as_bytes()), "Somebody").unwrap();
        assert!(has("github.com/somebody/skyarch"));
        assert!(has("SOMEBODY"));
        assert!(!has("somebod y"));
        assert!(!has(""));
    }
}
