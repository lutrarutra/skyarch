//! Whether a Mac's image is as the installer of Asahi Linux needs it. That one finds out only when it has divided the disk,
//! so it is looked at before it is published. What it asks for is in its osinstall.py and util.py, version 0.9.2.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::{Result, at, tool};

/// The root file system in it.
const ROOT: &str = "root.img";
/// The icon for Apple's start menu, which needn't be there.
pub const ICON: &str = "skyarch.icns";
/// What has to be on the EFI partition: the second m1n1 with U-Boot, which the first one starts, and what that starts.
pub const BOOT: &str = "m1n1/boot.bin";
const LOADER: &str = "EFI/BOOT/BOOTAA64.EFI";
/// The most that may be on the EFI partition. The Mac's firmware comes to it as well.
const MOST_ESP: u64 = 300 << 20;

/// What the list for the installer says of an image.
#[derive(Debug, PartialEq, Eq)]
pub struct Image {
    /// How large the root file system is.
    pub root: u64,
    pub icon: bool,
}

/// A file or folder in a zip.
#[derive(Debug, Clone)]
struct Entry {
    name: String,
    method: u16,
    flags: u16,
    size: u64,
    /// As Unix has it: what it is, and who may do what.
    mode: u32,
}

/// Looks at the image, and reads all of it once: the zip has a sum of each file.
pub fn look(file: &Path) -> Result<Image> {
    let mut opened = File::open(file).map_err(|e| at(file, e))?;
    let entries = entries(&mut opened).map_err(|e| format!("{}: {e}", file.display()))?;
    let image = fits(&entries).map_err(|e| format!("{}: {e}", file.display()))?;
    let read = tool("bsdtar")
        .arg("-xOf")
        .arg(file)
        .stdout(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("bsdtar: {e}"))?;
    if !read.success() {
        return Err(format!("{} is broken: bsdtar: {read}", file.display()));
    }
    Ok(image)
}

fn fits(entries: &[Entry]) -> Result<Image> {
    let mut seen = BTreeSet::new();
    let mut esp = 0;
    for entry in entries {
        let name = entry.name.as_str();
        if !seen.insert(name) {
            return Err(format!("{name} is there twice"));
        }
        // Stored and deflate: Python's zipfile has them always.
        if ![0, 8].contains(&entry.method) || entry.flags & 1 != 0 {
            return Err(format!(
                "{name} is packed in a way that the installer can't read"
            ));
        }
        if name.starts_with('/') || name.split('/').any(|part| part == "..") {
            return Err(format!("{name} is outside"));
        }
        let Some(inner) = name.strip_prefix("esp/") else {
            if ![ROOT, ICON].contains(&name) {
                return Err(format!("{name} doesn't belong there"));
            }
            continue;
        };
        // It makes no folder that isn't named, and FAT has no links.
        if entry.mode & 0o170_000 == 0o120_000 {
            return Err(format!(
                "{name} is a link, which the EFI partition can't have"
            ));
        }
        let folder = name.trim_end_matches('/').rsplit_once('/');
        if let Some((folder, _)) = folder
            && !inner.is_empty()
            && !seen.contains(format!("{folder}/").as_str())
        {
            return Err(format!("the folder {folder}/ isn't named before {name}"));
        }
        if inner.starts_with("vendorfw") {
            return Err(format!("{name}: the installer makes that folder itself"));
        }
        esp += entry.size;
    }
    for name in [BOOT, LOADER] {
        if !seen.contains(format!("esp/{name}").as_str()) {
            return Err(format!("esp/{name} isn't in it"));
        }
    }
    if esp > MOST_ESP {
        return Err(format!("esp/ has {esp} bytes, more than {MOST_ESP}"));
    }
    let root = entries.iter().find(|entry| entry.name == ROOT);
    let root = root.ok_or(format!("{ROOT} isn't in it"))?.size;
    if root == 0 || root % 4096 != 0 {
        return Err(format!("{ROOT} has {root} bytes, not a multiple of 4096"));
    }
    Ok(Image {
        root,
        icon: seen.contains(ICON),
    })
}

/// The list at a zip's end, also of one with files over 4 GB (zip64).
fn entries(file: &mut (impl Read + Seek)) -> Result<Vec<Entry>> {
    const BROKEN: &str = "isn't a whole zip";
    let io = |e: std::io::Error| e.to_string();
    let length = file.seek(SeekFrom::End(0)).map_err(io)?;
    // Its end: 22 bytes, a remark of up to 65535 behind them, and 20 bytes of zip64 before.
    let end = read_at(file, length.saturating_sub(22 + 65535 + 20), None)?;
    let last = end
        .windows(4)
        .rposition(|bytes| bytes == b"PK\x05\x06")
        .ok_or(BROKEN)?;
    let record = &end[last..];
    let mut size = number(record, 12, 4).ok_or(BROKEN)?;
    let mut start = number(record, 16, 4).ok_or(BROKEN)?;
    if let Some(locator) = last.checked_sub(20).map(|at| &end[at..])
        && locator.starts_with(b"PK\x06\x07")
    {
        let large = number(locator, 8, 8).ok_or(BROKEN)?;
        let large = read_at(file, large, Some(56))?;
        if !large.starts_with(b"PK\x06\x06") {
            return Err(BROKEN.into());
        }
        size = number(&large, 40, 8).ok_or(BROKEN)?;
        start = number(&large, 48, 8).ok_or(BROKEN)?;
    }
    // An image has some hundred files.
    if size > 16 << 20 || start.saturating_add(size) > length {
        return Err(BROKEN.into());
    }
    let list = read_at(file, start, Some(size))?;
    let mut rest = list.as_slice();
    let mut entries = Vec::new();
    while !rest.is_empty() {
        let (entry, length) = entry(rest).ok_or(BROKEN)?;
        entries.push(entry);
        rest = rest.get(length..).ok_or(BROKEN)?;
    }
    Ok(entries)
}

/// The first entry in this part of the list, and how long it is.
fn entry(list: &[u8]) -> Option<(Entry, usize)> {
    if !list.starts_with(b"PK\x01\x02") {
        return None;
    }
    let short = |at| number(list, at, 2).and_then(|n| u16::try_from(n).ok());
    let long = |at| short(at).map(usize::from);
    let (name, extra, remark) = (long(28)?, long(30)?, long(32)?);
    let mut size = number(list, 24, 4)?;
    if size == u64::from(u32::MAX) {
        // The real one is in a field with the number 1, and the first there of what didn't fit.
        let mut fields = list.get(46 + name..46 + name + extra)?;
        loop {
            let length = usize::try_from(number(fields, 2, 2)?).ok()?;
            if number(fields, 0, 2)? == 1 {
                size = number(fields, 4, 8)?;
                break;
            }
            fields = fields.get(4 + length..)?;
        }
    }
    let entry = Entry {
        name: String::from_utf8(list.get(46..46 + name)?.to_vec()).ok()?,
        method: short(10)?,
        flags: short(8)?,
        size,
        mode: u32::try_from(number(list, 38, 4)? >> 16).ok()?,
    };
    Some((entry, 46 + name + extra + remark))
}

/// `length` bytes from there, or all to the end.
fn read_at(file: &mut (impl Read + Seek), from: u64, length: Option<u64>) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(from))
        .and_then(|_| {
            file.take(length.unwrap_or(u64::MAX))
                .read_to_end(&mut bytes)
        })
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// A number of so many bytes, the smallest first.
fn number(bytes: &[u8], at: usize, length: usize) -> Option<u64> {
    let bytes = bytes.get(at..at + length)?;
    Some(
        bytes
            .iter()
            .rev()
            .fold(0, |n, byte| (n << 8) | u64::from(*byte)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64) -> Entry {
        Entry {
            name: name.into(),
            method: 8,
            flags: 0,
            size,
            mode: 0o100_644,
        }
    }

    fn good() -> Vec<Entry> {
        [
            ("esp/", 0),
            ("esp/EFI/", 0),
            ("esp/EFI/BOOT/", 0),
            ("esp/EFI/BOOT/BOOTAA64.EFI", 9),
            ("esp/m1n1/", 0),
            ("esp/m1n1/boot.bin", 9),
            ("root.img", 8 << 30),
        ]
        .map(|(name, size)| file(name, size))
        .to_vec()
    }

    #[test]
    fn an_image_that_the_installer_takes() {
        let mut image = good();
        let root = 8 << 30;
        assert_eq!(fits(&image), Ok(Image { root, icon: false }));
        image.push(file(ICON, 5));
        assert_eq!(fits(&image), Ok(Image { root, icon: true }));
    }

    #[test]
    fn what_the_installer_would_fail_at_is_refused() {
        let refused = |change: &dyn Fn(&mut Vec<Entry>), why: &str| {
            let mut image = good();
            change(&mut image);
            let said = fits(&image).unwrap_err();
            assert!(said.contains(why), "{said}");
        };
        refused(&|image| image[6].size += 512, "multiple of 4096");
        refused(&|image| drop(image.remove(6)), "root.img isn't in it");
        refused(&|image| drop(image.remove(5)), "boot.bin isn't in it");
        refused(&|image| drop(image.remove(4)), "isn't named before");
        refused(&|image| image[6].method = 93, "can't read");
        refused(&|image| image[6].flags = 1, "can't read");
        refused(&|image| image[5].mode = 0o120_777, "is a link");
        refused(&|image| image[5].size = 1 << 30, "more than");
        refused(&|image| image.push(file("esp/vendorfw/", 0)), "itself");
        refused(&|image| image.push(file("esp/../a", 0)), "outside");
        refused(&|image| image.push(file("notes", 0)), "belong");
        refused(&|image| image.push(file("root.img", 4096)), "twice");
    }

    #[test]
    fn a_size_over_4_gb_is_read() {
        let mut list = b"PK\x01\x02".to_vec();
        list.resize(46, 0);
        list[10] = 8;
        list[24..28].fill(0xff);
        list[28] = 8;
        list[30] = 4 + 1 + 4 + 8;
        list.extend(b"root.img");
        list.extend([9, 0, 1, 0, 0]);
        list.extend([1, 0, 8, 0]);
        list.extend((5_u64 << 30).to_le_bytes());
        let (entry, length) = entry(&list).unwrap();
        assert_eq!(
            (entry.name.as_str(), entry.size, length),
            (ROOT, 5 << 30, list.len())
        );
        assert!(entries(&mut std::io::Cursor::new(b"no zip")).is_err());
    }
}
