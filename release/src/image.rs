//! What people install skyarch from: an image for Macs and one for a PC's USB stick, each published by itself.
//!
//! ```text
//! downloads/versions.json                       what the website shows
//! downloads/mac/skyarch-mac-VERSION.zip .sh     the image, and the script that installs it
//! downloads/mac/install.sh installer_data.json  the newest one's script, and its list for Asahi's installer
//! downloads/mac/asahi-installer-…               that installer
//! downloads/pc/skyarch-pc-VERSION.iso .iso.sha256 .iso.sig
//! ```
//!
//! Large files first, what points to them after that, and the website's list last. The last two of each stay.

use std::fmt::Write;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use crate::sign::{Keyring, Signer};
use crate::store::{LIST, PACKAGE, Store};
use crate::wait::quoted;
use crate::zip::{self, Image};
use crate::{Result, Temporary, at, make_folder, read, setting, sha256, time, write};

/// The website's list. Its form is that of the website's `src/lib/versions.js`, which uses none of it if anything is wrong.
const VERSIONS: &str = "downloads/versions.json";
/// The website keeps it that long too.
const VERSIONS_CACHE: &str = "public, max-age=60";
const MAX_CHANGES: usize = 300;
const MAX_VERSION: usize = 32;
/// How many of each stay.
const KEEP: usize = 2;

const SCRIPT: &str = include_str!("../mac/install.sh");
const LIST_BEGINS: &str = "<<'END_OF_LIST'\n";
const LIST_ENDS: &str = "\nEND_OF_LIST\n";
/// Where the script tells people to read on.
const DOCS: &str = "https://github.com/lutrarutra/skyarch/blob/main/docs/download.md";

/// The installer of Asahi Linux, of one version. skyarch has a copy, as old ones are taken away there. For another
/// version, read what changed in what docs/release.md names, and try it on a Mac.
const INSTALLER: &str = "asahi-installer-v0.9.2.tar.gz";
const INSTALLER_FROM: &str = "https://cdn.asahilinux.org/installer/installer-v0.9.2.tar.gz";
const INSTALLER_SIZE: u64 = 22_215_466;
const INSTALLER_SUM: &str = "484d999e53b4aef27d17c4478e49567e96842f8a6cb35c073a0df5bf0bbe8276";
const INSTALLER_LICENSE: &str = include_str!("../mac/asahi-installer.txt");

/// The EFI partition's size, as Asahi's own list has it.
const ESP: u64 = 500 << 20;
/// What the installer makes besides, for what Apple's side needs to start another system (`STUB_SIZE` in its main.py).
const STUB: u64 = 2_500_000_000;
/// It makes partitions in steps of this (`PART_ALIGN`).
const STEP: u64 = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Computer {
    Mac,
    Pc,
}

/// A line of the website's list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Version {
    version: String,
    date: String,
    computer: String,
    url: String,
    size: u64,
    sha256: String,
    changes: String,
}

impl Computer {
    fn named(name: &str) -> Result<Self> {
        match name {
            "mac" => Ok(Self::Mac),
            "pc" => Ok(Self::Pc),
            _ => Err(format!("{name:?} is neither mac nor pc")),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Mac => "mac",
            Self::Pc => "pc",
        }
    }

    /// The files of a version, by their endings. The first is the image.
    fn endings(self) -> &'static [&'static str] {
        match self {
            Self::Mac => &[".zip", ".sh"],
            Self::Pc => &[".iso", ".iso.sha256", ".iso.sig"],
        }
    }

    fn folder(self) -> String {
        format!("downloads/{}/", self.name())
    }

    fn key(self, version: &str, ending: &str) -> String {
        format!("{}skyarch-{}-{version}{ending}", self.folder(), self.name())
    }

    /// Which version the file `key` is of.
    fn version_of(self, key: &str) -> Option<&str> {
        let rest = key
            .strip_prefix(&self.folder())?
            .strip_prefix(&format!("skyarch-{}-", self.name()))?;
        self.endings()
            .iter()
            .find_map(|ending| rest.strip_suffix(ending))
    }
}

/// Publishes the image `file`; `changes` is what the website says is new in it.
pub fn publish(file: &Path, changes: &str) -> Result {
    let (computer, version) = named(file)?;
    let changes = changes.trim();
    fit_for_the_list(changes)?;
    println!("Looking at {}", file.display());
    let image = look(computer, file)?;
    let (size, sum) = (length(file)?, sha256(file)?);

    let store = Store::open()?;
    let work = Temporary::new()?;
    let versions = present(&store, &work.0)?;

    let key = computer.key(&version, computer.endings()[0]);
    if store.all(&key)?.iter().any(|there| there.key == key) {
        println!("{key} is there already");
    } else {
        println!("Uploading {key}, {size} bytes");
        store.put_large(&key, file, PACKAGE)?;
    }
    // As everybody gets it, before anything points to it.
    arrives(&store, &key, &sum).map_err(|e| {
        format!(
            "{e}. Nothing points to it yet. If another image of this version was published before, give this one another \
             version, such as {version}-2"
        )
    })?;

    let mut entry = Version {
        date: time("now", "%Y-%m-%d")?,
        computer: computer.name().into(),
        url: format!("{}/{key}", store.public()),
        size,
        sha256: sum.clone(),
        changes: changes.into(),
        version,
    };
    if let Some(image) = image {
        put_installer(&store, &work.0)?;
        let script = script(store.public(), &entry.version, size, &sum, &image);
        let key = computer.key(&entry.version, ".sh");
        put_text(&store, &work.0, &[(&key, &script)], LIST)?;
        make_newest(&store, &work.0, &script)?;
        // The website makes a command of it. Its sum is the script's, which has that of the image.
        entry.url = format!("{}/{key}", store.public());
        entry.size += INSTALLER_SIZE;
        let file = work.0.join("script");
        write(&file, script.as_bytes())?;
        entry.sha256 = sha256(&file)?;
    } else {
        sign(&store, &work.0, file, &key, &sum)?;
    }

    let versions = with(versions, entry);
    put_versions(&store, &work.0, &versions)?;
    println!("{}: published", file.display());
    if let Err(e) = tidy(&store, computer, &versions) {
        // The next one does it as well.
        println!("::warning::old images weren't deleted: {e}");
    }
    Ok(())
}

/// Checks an image and writes what would go with it into `folder`, without the store.
pub fn try_out(file: &Path, folder: &Path) -> Result {
    let (computer, version) = named(file)?;
    if let Some(image) = look(computer, file)? {
        let address = setting("R2_BUCKET_URL").unwrap_or("https://r2.skyarch.ai".into());
        let address = address.trim_end_matches('/');
        let script = script(address, &version, length(file)?, &sha256(file)?, &image);
        make_folder(folder)?;
        write(&folder.join("install.sh"), script.as_bytes())?;
        let list = list_for_everybody(address, &script)?;
        write(&folder.join("installer_data.json"), list.as_bytes())?;
        println!("The installer asks for at least {} bytes", needed(&image));
    }
    println!("{} can be published", file.display());
    Ok(())
}

/// Takes the newest one off the website, so that the one before is the newest again. Its files stay until the next is
/// published, and publishing it again brings it back.
pub fn back(computer: &str) -> Result {
    let computer = Computer::named(computer)?;
    let store = Store::open()?;
    let work = Temporary::new()?;
    let mut versions = present(&store, &work.0)?;
    let mut of_it = (0..versions.len()).filter(|n| versions[*n].computer == computer.name());
    let (Some(newest), Some(before)) = (of_it.next(), of_it.next()) else {
        return Err(format!("there is no {} image before", computer.name()));
    };
    let bad = versions[newest].version.clone();
    let good = versions[before].version.clone();
    let key = computer.key(&good, computer.endings()[0]);
    if store.all(&key)?.is_empty() {
        return Err(format!("{key} isn't there any more"));
    }
    if computer == Computer::Mac {
        let file = work.0.join("script");
        let key = computer.key(&good, ".sh");
        if !store.get(&key, &file)? || sha256(&file)? != versions[before].sha256 {
            return Err(format!("{key} isn't the one that was published"));
        }
        let script = String::from_utf8(read(&file)?).map_err(|e| format!("{key}: {e}"))?;
        make_newest(&store, &work.0, &script)?;
    }
    versions.remove(newest);
    put_versions(&store, &work.0, &versions)?;
    println!(
        "{}: {good} is the newest again, and {bad} is off the website",
        computer.name()
    );
    Ok(())
}

/// Says what the website shows.
pub fn show() -> Result {
    let work = Temporary::new()?;
    for one in present(&Store::open()?, &work.0)? {
        println!(
            "{:3}  {}  {}  {}",
            one.computer, one.version, one.date, one.changes
        );
    }
    Ok(())
}

/// The computer and the version that the file's name says.
fn named(file: &Path) -> Result<(Computer, String)> {
    let name = file.file_name().and_then(|name| name.to_str());
    let name = name.unwrap_or_default();
    for computer in [Computer::Mac, Computer::Pc] {
        let image = computer.endings()[0];
        if let Some(version) = computer.version_of(&format!("{}{name}", computer.folder()))
            && name.ends_with(image)
            && version.len() <= MAX_VERSION
            && version.starts_with(|c: char| c.is_ascii_alphanumeric())
            && version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        {
            return Ok((computer, version.into()));
        }
    }
    Err(format!(
        "{name:?} is neither skyarch-mac-VERSION.zip nor skyarch-pc-VERSION.iso"
    ))
}

/// The website uses nothing of a list with a text that it doesn't take, so this is stricter than it is.
fn fit_for_the_list(changes: &str) -> Result {
    let plain = |c: char| {
        c == ' ' || c.is_alphanumeric() || c.is_ascii_punctuation() || "‘’“”–—…·€".contains(c)
    };
    if changes.is_empty() || changes.encode_utf16().count() > MAX_CHANGES {
        return Err(format!(
            "what is new has to be one line of at most {MAX_CHANGES} characters"
        ));
    }
    match changes.chars().find(|c| !plain(*c) || "<>".contains(*c)) {
        Some(c) => Err(format!("what is new may not have {c:?} in it")),
        None => Ok(()),
    }
}

/// Whether it is an image, and for a Mac what is in it.
fn look(computer: Computer, file: &Path) -> Result<Option<Image>> {
    if computer == Computer::Mac {
        return zip::look(file).map(Some);
    }
    let mut begin = [0; 5];
    let mut opened = fs::File::open(file).map_err(|e| at(file, e))?;
    // Where ISO 9660 says that it is one.
    let read = opened
        .seek(SeekFrom::Start(32769))
        .and_then(|_| opened.read_exact(&mut begin));
    if read.is_err() || begin != *b"CD001" {
        return Err(format!("{} isn't an ISO", file.display()));
    }
    Ok(None)
}

fn length(file: &Path) -> Result<u64> {
    fs::metadata(file)
        .map(|about| about.len())
        .map_err(|e| at(file, e))
}

// --------------------------------------------------------------------------------------------------- for Macs

/// What the installer asks for at least: twice the image, for updates (`min_recommended_size` in its osinstall.py).
fn needed(image: &Image) -> u64 {
    let whole = |size: u64| size.next_multiple_of(STEP);
    STUB / STEP * STEP + 2 * (whole(ESP) + whole(image.root))
}

/// The list for Asahi's installer. `package` is the image, by its name where the script has put it, or by its address.
fn list(package: &str, version: &str, image: &Image) -> String {
    let icon = if image.icon {
        format!("\n      \"icon\": \"{}\",", zip::ICON)
    } else {
        String::new()
    };
    // The firmware of macOS 13.5 is the one that Asahi's kernel knows on M1 and M2 with all of it: HDMI, microphones.
    format!(
        r#"{{
  "os_list": [
    {{
      "name": "skyarch {version}",
      "default_os_name": "skyarch",
      "boot_object": "m1n1.bin",
      "next_object": "{}",
      "package": "{package}",{icon}
      "supported_fw": ["13.5"],
      "partitions": [
        {{
          "name": "EFI",
          "type": "EFI",
          "size": "{ESP}B",
          "format": "fat",
          "volume_id": "0x5c7a2c01",
          "copy_firmware": true,
          "copy_installer_data": true,
          "source": "esp"
        }},
        {{
          "name": "Root",
          "type": "Linux",
          "size": "{}B",
          "expand": true,
          "image": "root.img"
        }}
      ]
    }}
  ]
}}"#,
        zip::BOOT,
        image.root
    )
}

/// The script that installs this image and no other.
fn script(address: &str, version: &str, size: u64, sum: &str, image: &Image) -> String {
    let package = format!("skyarch-mac-{version}.zip");
    let values = [
        ("VERSION", version.to_owned()),
        ("DOCS", DOCS.to_owned()),
        ("FILES", format!("{address}/downloads/mac")),
        ("IMAGE_SIZE", size.to_string()),
        ("IMAGE_SUM", sum.to_owned()),
        ("INSTALLER", INSTALLER.to_owned()),
        ("INSTALLER_SIZE", INSTALLER_SIZE.to_string()),
        ("INSTALLER_SUM", INSTALLER_SUM.to_owned()),
        ("NEEDED", needed(image).to_string()),
        ("LIST", list(&package, version, image)),
    ];
    let mut script = SCRIPT.to_owned();
    for (name, value) in values {
        script = script.replace(&format!("@{name}@"), &value);
    }
    script
}

/// The list in the script, with the image's whole address: for whoever starts Asahi's installer in another way.
fn list_for_everybody(address: &str, script: &str) -> Result<String> {
    let list = script
        .split_once(LIST_BEGINS)
        .and_then(|(_, rest)| rest.split_once(LIST_ENDS))
        .ok_or("the script has no list in it")?
        .0;
    let name = "\"package\": \"";
    Ok(list.replace(name, &format!("{name}{address}/downloads/mac/")) + "\n")
}

/// Makes this script, and the list in it, the ones that have no version in their names.
fn make_newest(store: &Store, work: &Path, script: &str) -> Result {
    let list = list_for_everybody(store.public(), script)?;
    put_text(
        store,
        work,
        &[
            ("downloads/mac/installer_data.json", &list),
            ("downloads/mac/install.sh", script),
        ],
        LIST,
    )
}

/// Asahi's installer, if it isn't there yet.
fn put_installer(store: &Store, work: &Path) -> Result {
    let key = format!("{}{INSTALLER}", Computer::Mac.folder());
    if store.all(&key)?.is_empty() {
        let file = work.join("installer");
        println!("Fetching {INSTALLER_FROM}");
        if !Store::fetch(INSTALLER_FROM, &file)? || sha256(&file)? != INSTALLER_SUM {
            return Err(format!("{INSTALLER_FROM} isn't what it was"));
        }
        let license = format!("{}.txt", key.trim_end_matches(".tar.gz"));
        put_text(store, work, &[(&license, INSTALLER_LICENSE)], LIST)?;
        store.put(&key, &file, PACKAGE, true)?;
    }
    arrives(store, &key, INSTALLER_SUM)
}

// ---------------------------------------------------------------------------------------------------- for PCs

/// The ISO's sum and signature, for people to check it with.
fn sign(store: &Store, work: &Path, file: &Path, key: &str, sum: &str) -> Result {
    let signature = work.join("signature");
    let keyring = Keyring::open()?;
    Signer::open()?.sign(file, &signature)?;
    keyring.check(file, &signature)?;
    store.put(&format!("{key}.sig"), &signature, LIST, false)?;
    let name = key.rsplit('/').next().unwrap_or_default();
    let line = format!("{sum}  {name}\n");
    put_text(store, work, &[(&format!("{key}.sha256"), &line)], LIST)
}

// --------------------------------------------------------------------------------------------------- the store

/// Whether everybody gets the file, with this sum.
fn arrives(store: &Store, key: &str, sum: &str) -> Result {
    let mut tries = 0;
    loop {
        let why = match store.public_sum(key) {
            Ok(there) if there == sum => {
                println!("{key} arrives as it should");
                return Ok(());
            }
            Ok(_) => "arrives with other content".into(),
            Err(e) => format!("doesn't arrive: {e}"),
        };
        tries += 1;
        if tries == 3 {
            return Err(format!("{}/{key} {why}", store.public()));
        }
        sleep(Duration::from_secs(5));
    }
}

/// Puts these texts there together, and looks whether everybody gets them.
fn put_text(store: &Store, work: &Path, texts: &[(&str, &str)], cache: &str) -> Result {
    let mut files = Vec::new();
    for (n, (key, text)) in texts.iter().enumerate() {
        let file = work.join(format!("text-{n}"));
        write(&file, text.as_bytes())?;
        files.push(((*key).to_owned(), file));
    }
    let asked: Vec<(String, &Path)> = files
        .iter()
        .map(|(key, file)| (key.clone(), file.as_path()))
        .collect();
    store.put_together(&asked, cache)?;
    let fetched = work.join("fetched");
    for (key, text) in texts {
        let mut tries = 0;
        while !store.get_public(key, &fetched)? || read(&fetched)? != text.as_bytes() {
            tries += 1;
            // Longer than any of them may be kept on the way.
            if tries == 30 {
                return Err(format!(
                    "{}/{key} still gives something else than the new one: does something on the way keep it, such as a \
                     cache rule?",
                    store.public()
                ));
            }
            sleep(Duration::from_secs(3));
        }
    }
    Ok(())
}

/// What the website's list has now.
fn present(store: &Store, work: &Path) -> Result<Vec<Version>> {
    let file = work.join("versions");
    if !store.get(VERSIONS, &file)? {
        return Ok(Vec::new());
    }
    let text = String::from_utf8(read(&file)?).map_err(|e| format!("{VERSIONS}: {e}"))?;
    parsed(&text)
}

fn put_versions(store: &Store, work: &Path, versions: &[Version]) -> Result {
    put_text(
        store,
        work,
        &[(VERSIONS, &rendered(versions))],
        VERSIONS_CACHE,
    )
}

/// The list with this one as the newest of its kind, and no more of them than stay. Of two of one day the first is the
/// newer one for the website.
fn with(versions: Vec<Version>, new: Version) -> Vec<Version> {
    let mut of_it = 1;
    let mut all = vec![new];
    for one in versions {
        if one.computer == all[0].computer {
            if one.version == all[0].version || of_it == KEEP {
                continue;
            }
            of_it += 1;
        }
        all.push(one);
    }
    all
}

/// Deletes the images of this kind that the website doesn't show any more.
fn tidy(store: &Store, computer: Computer, versions: &[Version]) -> Result {
    for object in store.all(&computer.folder())? {
        if let Some(version) = computer.version_of(&object.key)
            && !versions
                .iter()
                .any(|one| one.computer == computer.name() && one.version == version)
        {
            println!("{} is deleted: no longer needed", object.key);
            store.delete(&object.key)?;
        }
    }
    Ok(())
}

fn rendered(versions: &[Version]) -> String {
    let mut text = String::from("{\n  \"format\": 1,\n  \"versions\": [");
    for (n, one) in versions.iter().enumerate() {
        let comma = if n > 0 { "," } else { "" };
        write!(
            text,
            r#"{comma}
    {{
      "version": "{}",
      "date": "{}",
      "computer": "{}",
      "url": "{}",
      "size": {},
      "sha256": "{}",
      "changes": {}
    }}"#,
            one.version,
            one.date,
            one.computer,
            one.url,
            one.size,
            one.sha256,
            quoted(&one.changes)
        )
        .expect("a String");
    }
    text + "\n  ]\n}\n"
}

/// Reads what [`rendered`] wrote. Anything else is refused, so nothing in it is lost by writing it anew.
fn parsed(text: &str) -> Result<Vec<Version>> {
    let mut versions: Vec<Version> = Vec::new();
    for line in text.lines() {
        if line == "    {" {
            versions.push(Version::default());
        }
        let field = line
            .strip_prefix("      \"")
            .and_then(|line| line.split_once("\": "));
        if let (Some((name, value)), Some(one)) = (field, versions.last_mut()) {
            let value = value.strip_suffix(',').unwrap_or(value);
            let value = unquoted(value);
            match name {
                "version" => one.version = value,
                "date" => one.date = value,
                "computer" => one.computer = value,
                "url" => one.url = value,
                "size" => one.size = value.parse().unwrap_or_default(),
                "sha256" => one.sha256 = value,
                "changes" => one.changes = value,
                _ => {}
            }
        }
    }
    if rendered(&versions) == text {
        Ok(versions)
    } else {
        Err(format!(
            "{VERSIONS} isn't as this program writes it. Was it changed by hand?"
        ))
    }
}

fn unquoted(value: &str) -> String {
    let inner = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'));
    let mut chars = inner.unwrap_or(value).chars();
    let mut text = String::new();
    while let Some(c) = chars.next() {
        text.extend(if c == '\\' { chars.next() } else { Some(c) });
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(computer: &str, version: &str) -> Version {
        Version {
            version: version.into(),
            computer: computer.into(),
            size: 7,
            changes: r#"A "new" \ way, and more,"#.into(),
            ..Version::default()
        }
    }

    #[test]
    fn a_files_name_says_what_it_is() {
        let of = |name: &str| named(Path::new(name)).map(|(kind, version)| (kind.name(), version));
        assert_eq!(
            of("a/skyarch-mac-0.0.1-r1506.zip"),
            Ok(("mac", "0.0.1-r1506".into()))
        );
        assert_eq!(
            of("skyarch-pc-0.0.1-r1506-2.iso"),
            Ok(("pc", "0.0.1-r1506-2".into()))
        );
        for wrong in [
            "skyarch-mac-1.iso",
            "skyarch-mac-1.sh",
            "skyarch-mac-.zip",
            "skyarch-pc--1.iso",
            "skyarch-pc-1 2.iso",
            "skyarch-pc-1.iso.sig",
            "other.zip",
        ] {
            assert!(of(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_websites_list_is_read_as_it_was_written() {
        let versions = [version("mac", "2"), version("pc", "1")];
        let text = rendered(&versions);
        assert_eq!(parsed(&text).unwrap(), versions);
        assert_eq!(parsed(&rendered(&[])).unwrap(), []);
        assert!(parsed(&text.replace("\"size\": 7", "\"size\": \"7\"")).is_err());
        assert!(parsed(&text.replace("  \"format\"", " \"format\"")).is_err());
        assert!(parsed("").is_err());
    }

    #[test]
    fn two_of_each_stay_and_the_other_kind_is_left_alone() {
        let names = |versions: &[Version]| {
            let names = versions
                .iter()
                .map(|one| format!("{}{}", one.computer, one.version));
            names.collect::<Vec<_>>().join(" ")
        };
        let mut versions = Vec::new();
        for (computer, name) in [
            ("mac", "1"),
            ("pc", "1"),
            ("mac", "2"),
            ("mac", "3"),
            ("mac", "3"),
        ] {
            versions = with(versions, version(computer, name));
        }
        assert_eq!(names(&versions), "mac3 mac2 pc1");
    }

    #[test]
    fn a_text_that_the_website_doesnt_take_is_refused() {
        assert!(fit_for_the_list("The first one – with “Wi-Fi” & \\ é.").is_ok());
        for wrong in ["", "a\nb", "<b>", "a\u{200b}b", &"x".repeat(301)] {
            assert!(fit_for_the_list(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn the_script_has_all_that_it_needs() {
        let image = Image {
            root: 8 << 30,
            icon: true,
        };
        let script = script("https://example.com", "1-r2", 5, &"a".repeat(64), &image);
        let left = script.split('@').skip(1).step_by(2).find(|word| {
            !word.is_empty() && word.chars().all(|c| c.is_ascii_uppercase() || c == '_')
        });
        assert_eq!(left, None);
        // 2.5 GB, and twice 500 MiB and 8 GiB.
        assert!(script.contains("needed=20728250368\n"));
        assert!(script.contains("\"package\": \"skyarch-mac-1-r2.zip\""));
        let list = list_for_everybody("https://example.com", &script).unwrap();
        assert!(list.starts_with("{\n") && list.ends_with("}\n"));
        assert!(list.contains("\"https://example.com/downloads/mac/skyarch-mac-1-r2.zip\""));
    }
}
