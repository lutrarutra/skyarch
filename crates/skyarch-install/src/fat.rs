//! Whether a file is on a FAT file system, to tell a partition that Windows starts from.
//!
//! Only reads, and mounts nothing, as `ntfs.rs`. What isn't understood is an error.

use std::fs::File;
use std::io::{Error, Result};
use std::os::unix::fs::FileExt;
use std::path::Path;

/// The most a folder may have by the format's rules: 65536 entries.
const MOST: usize = 65536 * ENTRY;
const ENTRY: usize = 32;

/// Whether there is a file at `path`, with something in it, in the file system that begins at byte `at` of the device.
/// Capital letters are the same as small ones.
pub fn has(device: &Path, at: u64, path: &str) -> Result<bool> {
    let fat = Fat::open(device, at)?;
    let mut folder = fat.top()?;
    let mut names = path.split('/').filter(|name| !name.is_empty()).peekable();
    while let Some(name) = names.next() {
        let Some(found) = find(&folder, name) else {
            return Ok(false);
        };
        if names.peek().is_none() {
            return Ok(!found.is_folder && found.size > 0);
        }
        if !found.is_folder {
            return Ok(false);
        }
        folder = fat.chain(found.cluster)?;
    }
    Ok(false)
}

/// The width of an entry in the table of clusters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Fat12,
    Fat16,
    Fat32,
}

struct Fat {
    file: File,
    kind: Kind,
    /// Where the table of clusters, the top folder of the older kinds, and the clusters begin, in bytes of the device.
    table: u64,
    old_top: u64,
    old_top_size: usize,
    data: u64,
    cluster: u64,
    clusters: u64,
    /// The top folder's first cluster (FAT32).
    top: u32,
}

impl Fat {
    fn open(device: &Path, at: u64) -> Result<Fat> {
        let file = File::open(device)?;
        let mut boot = [0; 512];
        file.read_exact_at(&mut boot, at)?;
        let u16_at = |at: usize| u64::from(u16::from_le_bytes([boot[at], boot[at + 1]]));
        let u32_at = |at: usize| u16_at(at) | u16_at(at + 2) << 16;
        let (sector, per_cluster) = (u16_at(11), u64::from(boot[13]));
        let (reserved, tables, entries) = (u16_at(14), u64::from(boot[16]), u16_at(17));
        let is_known = boot[510..] == [0x55, 0xaa]
            && [512, 1024, 2048, 4096].contains(&sector)
            && per_cluster.is_power_of_two()
            && reserved > 0
            && (1..=2).contains(&tables);
        if !is_known {
            return Err(odd("its first sector"));
        }
        let or = |small: u64, large: u64| if small == 0 { large } else { small };
        let (sectors, of_table) = (or(u16_at(19), u32_at(32)), or(u16_at(22), u32_at(36)));
        let old_top = reserved + tables * of_table;
        let old_top_size = entries * ENTRY as u64;
        let data = old_top + old_top_size.div_ceil(sector);
        let clusters = sectors
            .checked_sub(data)
            .filter(|_| of_table > 0)
            .ok_or_else(|| odd("its size"))?
            / per_cluster;
        // As Linux tells them apart: only FAT32 has no size at the old place.
        let kind = match u16_at(22) {
            0 => Kind::Fat32,
            _ if clusters > 4084 => Kind::Fat16,
            _ => Kind::Fat12,
        };
        Ok(Fat {
            file,
            kind,
            table: at + reserved * sector,
            old_top: at + old_top * sector,
            old_top_size: usize::try_from(old_top_size).map_err(Error::other)?,
            data: at + data * sector,
            cluster: per_cluster * sector,
            clusters,
            top: u32::try_from(u32_at(44)).map_err(Error::other)?,
        })
    }

    fn top(&self) -> Result<Vec<u8>> {
        if self.kind == Kind::Fat32 {
            return self.chain(self.top);
        }
        let mut bytes = vec![0; self.old_top_size];
        self.file.read_exact_at(&mut bytes, self.old_top)?;
        Ok(bytes)
    }

    /// All of a folder, which begins at this cluster.
    fn chain(&self, first: u32) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut cluster = first & 0x0fff_ffff;
        loop {
            // The first two are never used.
            let number = u64::from(cluster)
                .checked_sub(2)
                .filter(|number| *number < self.clusters)
                .ok_or_else(|| odd("a cluster's number"))?;
            let from = bytes.len();
            // Also ends a chain that leads back into itself.
            if from >= MOST {
                return Err(odd("a very large folder"));
            }
            bytes.resize(from + self.cluster as usize, 0);
            self.file
                .read_exact_at(&mut bytes[from..], self.data + number * self.cluster)?;
            match self.next(cluster)? {
                Some(next) => cluster = next,
                None => return Ok(bytes),
            }
        }
    }

    /// The cluster after this one, or none after the last.
    fn next(&self, cluster: u32) -> Result<Option<u32>> {
        let number = u64::from(cluster);
        let read = |at: u64, length: usize| -> Result<u32> {
            let mut bytes = [0; 4];
            self.file
                .read_exact_at(&mut bytes[..length], self.table + at)?;
            Ok(u32::from_le_bytes(bytes))
        };
        let (next, last) = match self.kind {
            Kind::Fat32 => (read(number * 4, 4)? & 0x0fff_ffff, 0x0fff_fff8),
            Kind::Fat16 => (read(number * 2, 2)?, 0xfff8),
            Kind::Fat12 => {
                let two = read(number * 3 / 2, 2)?;
                (
                    if number % 2 == 0 {
                        two & 0xfff
                    } else {
                        two >> 4
                    },
                    0xff8,
                )
            }
        };
        Ok((next < last).then_some(next))
    }
}

struct Found {
    is_folder: bool,
    cluster: u32,
    size: u32,
}

/// The file or folder with this name.
fn find(folder: &[u8], name: &str) -> Option<Found> {
    // A long name comes before the entry it is for, its end first.
    let mut long: Vec<u16> = Vec::new();
    let mut sum = 0;
    for entry in folder.as_chunks::<ENTRY>().0 {
        let u16_at = |at: usize| u16::from_le_bytes([entry[at], entry[at + 1]]);
        let kind = entry[11];
        match entry[0] {
            0 => return None,
            0xe5 => long.clear(),
            order if kind & 0x3f == 0x0f => {
                if order & 0x40 != 0 {
                    long.clear();
                }
                sum = entry[13];
                let places = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
                long.splice(0..0, places.map(u16_at));
            }
            _ => {
                // Written by a system that knows no long names, an entry can have another's before it.
                let is_its = sum
                    == entry[..11]
                        .iter()
                        .fold(0, |sum: u8, byte| sum.rotate_right(1).wrapping_add(*byte));
                let letters = long.split(|unit| *unit == 0).next().unwrap_or_default();
                let long_name = String::from_utf16_lossy(letters);
                let is_called = is_its && long_name.eq_ignore_ascii_case(name);
                let is_label = kind & 0x08 != 0;
                if !is_label && (is_called || short(entry).eq_ignore_ascii_case(name)) {
                    return Some(Found {
                        is_folder: kind & 0x10 != 0,
                        cluster: u32::from(u16_at(20)) << 16 | u32::from(u16_at(26)),
                        size: u32::from(u16_at(30)) << 16 | u32::from(u16_at(28)),
                    });
                }
                long.clear();
            }
        }
    }
    None
}

/// `BOOTMGFWEFI` is `BOOTMGFW.EFI`.
fn short(entry: &[u8; ENTRY]) -> String {
    let part = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim_end().to_owned();
    match (part(&entry[..8]), part(&entry[8..11])) {
        (name, end) if end.is_empty() => name,
        (name, end) => format!("{name}.{end}"),
    }
}

fn odd(what: &str) -> Error {
    Error::other(format!("FAT: {what} isn't as expected"))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    const LOADER: &str = "/EFI/Microsoft/Boot/bootmgfw.efi";

    pub struct Image(pub PathBuf);

    impl Drop for Image {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn image(name: &str) -> Image {
        let name = format!("skyarch-fat-{name}-{}.img", std::process::id());
        Image(std::env::temp_dir().join(name))
    }

    fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
        bytes[at..at + value.len()].copy_from_slice(value);
    }

    /// An entry as Windows writes it: a name that isn't 8 capital letters and 3 has a long one before it.
    fn entry(name: &str, short: &[u8; 11], kind: u8, cluster: u32, size: u32) -> Vec<u8> {
        let sum = short
            .iter()
            .fold(0, |sum: u8, byte| sum.rotate_right(1).wrapping_add(*byte));
        let mut units: Vec<u16> = name.encode_utf16().collect();
        if !units.len().is_multiple_of(13) {
            units.push(0);
        }
        units.resize(units.len().next_multiple_of(13), 0xffff);
        let mut all = Vec::new();
        let count = units.len() / 13;
        for (n, part) in units.chunks(13).enumerate().rev() {
            let mut one = [0; ENTRY];
            let last = if n + 1 == count { 0x40 } else { 0 };
            (one[0], one[11], one[13]) = ((n as u8 + 1) | last, 0x0f, sum);
            for (unit, at) in part
                .iter()
                .zip([1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30])
            {
                put(&mut one, at, &unit.to_le_bytes());
            }
            all.extend(one);
        }
        let mut one = [0; ENTRY];
        put(&mut one, 0, short);
        one[11] = kind;
        let cluster = cluster.to_le_bytes();
        put(&mut one, 20, &cluster[2..]);
        put(&mut one, 26, &cluster[..2]);
        put(&mut one, 28, &size.to_le_bytes());
        all.extend(one);
        all
    }

    /// A file system with Windows' loader in it, at 1 MiB of an image. The folder EFI goes over two clusters that aren't
    /// beside each other, with one deleted entry.
    fn make(name: &str, kind: Kind, size: u32) -> Image {
        const AT: u64 = 1 << 20;
        let (sectors, per_cluster) = match kind {
            Kind::Fat12 => (4000u32, 1u32),
            Kind::Fat16 => (40_000, 4),
            Kind::Fat32 => (204_800, 1),
        };
        let is_new = kind == Kind::Fat32;
        let (reserved, entries) = if is_new { (32, 0) } else { (1, 512) };
        let of_table: u32 = if is_new { 1600 } else { 48 };
        let mut boot = [0; 512];
        put(&mut boot, 11, &512u16.to_le_bytes());
        boot[13] = per_cluster as u8;
        put(&mut boot, 14, &(reserved as u16).to_le_bytes());
        boot[16] = 2;
        put(&mut boot, 17, &(entries as u16).to_le_bytes());
        if is_new {
            put(&mut boot, 32, &sectors.to_le_bytes());
            put(&mut boot, 36, &of_table.to_le_bytes());
            put(&mut boot, 44, &2u32.to_le_bytes());
        } else {
            put(&mut boot, 19, &(sectors as u16).to_le_bytes());
            put(&mut boot, 22, &(of_table as u16).to_le_bytes());
        }
        put(&mut boot, 510, &[0x55, 0xaa]);

        let made = image(name);
        let file = File::create(&made.0).unwrap();
        let write = |sector: u32, bytes: &[u8]| {
            file.write_all_at(bytes, AT + u64::from(sector) * 512)
                .unwrap();
        };
        write(0, &boot);
        let top = reserved + 2 * of_table;
        let data = top + entries * 32 / 512;
        let at = |cluster: u32| data + (cluster - 2) * per_cluster;
        let is_end = [
            (2, 0x0fff_ffff),
            (3, 9),
            (9, 0x0fff_ffff),
            (5, 0x0fff_ffff),
            (6, 0x0fff_ffff),
        ];
        let mut table = vec![0; 64];
        for (cluster, next) in is_end {
            let next: u32 = next;
            match kind {
                Kind::Fat32 => put(&mut table, cluster * 4, &(next | 0xa000_0000).to_le_bytes()),
                Kind::Fat16 => put(&mut table, cluster * 2, &(next as u16).to_le_bytes()),
                Kind::Fat12 => {
                    let (at, shift) = (cluster * 3 / 2, 4 * (cluster % 2));
                    let two = (next as u16 & 0xfff) << shift;
                    table[at] |= two as u8;
                    table[at + 1] |= (two >> 8) as u8;
                }
            }
        }
        write(reserved, &table);
        let mut first = entry("SYSTEM", b"SYSTEM     ", 0x08, 0, 0).split_off(ENTRY);
        first.extend(entry("EFI", b"EFI        ", 0x10, 3, 0).split_off(ENTRY));
        write(if is_new { at(2) } else { top }, &first);
        // Filled up to the end of its first cluster with entries of another.
        let mut folder = Vec::new();
        let mut gone = entry("Microsoft", b"MICROS~1   ", 0x10, 7, 0);
        for one in gone.chunks_mut(ENTRY) {
            one[0] = 0xe5;
        }
        folder.extend(gone);
        while folder.len() < (per_cluster * 512) as usize {
            folder.extend(entry("", b"OTHER      ", 0x10, 7, 0));
        }
        write(at(3), &folder);
        write(at(9), &entry("Microsoft", b"MICROS~1   ", 0x10, 5, 0));
        write(at(5), &entry("Boot", b"BOOT       ", 0x10, 6, 0));
        write(at(6), &entry("bootmgfw.efi", b"BOOTMGFWEFI", 0x20, 8, size));
        file.set_len(AT + u64::from(sectors) * 512).unwrap();
        made
    }

    /// One that Windows starts from, for other tests.
    pub fn windows(name: &str, size: u32) -> Image {
        make(name, Kind::Fat32, size)
    }

    #[test]
    fn windows_loader_is_found_on_each_kind() {
        for kind in [Kind::Fat12, Kind::Fat16, Kind::Fat32] {
            let made = make(&format!("{kind:?}"), kind, 5);
            assert_eq!(Fat::open(&made.0, 1 << 20).unwrap().kind, kind);
            let has = |path: &str| has(&made.0, 1 << 20, path).unwrap();
            assert!(has(LOADER), "{kind:?}");
            assert!(has("/efi/MICROSOFT/boot/BOOTMGFW.EFI"), "{kind:?}");
            for not in [
                "/EFI/Microsoft/Boot/other.efi",
                "/EFI/Microsoft/Boot",
                "/EFI/fedora/shimx64.efi",
                "/SYSTEM",
                "/EFI/Microsoft/Boot/bootmgfw.efi/more",
                "",
            ] {
                assert!(!has(not), "{kind:?} {not}");
            }
            let empty = make(&format!("{kind:?}-empty"), kind, 0);
            assert!(!super::has(&empty.0, 1 << 20, LOADER).unwrap());
        }
    }

    #[test]
    fn what_isnt_as_expected_is_an_error() {
        let made = image("odd");
        fs::write(&made.0, [0; 4096]).unwrap();
        assert!(has(&made.0, 0, LOADER).is_err());
        assert!(has(&made.0, 1 << 30, LOADER).is_err(), "it ends before");

        let made = make("loop", Kind::Fat32, 5);
        let file = fs::OpenOptions::new().write(true).open(&made.0).unwrap();
        // The top folder's chain leads back to itself, and is full of others.
        file.write_all_at(&2u32.to_le_bytes(), (1 << 20) + 32 * 512 + 8)
            .unwrap();
        assert!(has(&made.0, 1 << 20, LOADER).is_err());
        // Out of the file system.
        file.write_all_at(&0x0fff_0000u32.to_le_bytes(), (1 << 20) + 32 * 512 + 8)
            .unwrap();
        assert!(has(&made.0, 1 << 20, LOADER).is_err());
    }

    /// As other programs make it, where they are here.
    #[test]
    fn a_real_one_is_read() {
        let made = image("real");
        File::create(&made.0).unwrap().set_len(100 << 20).unwrap();
        let done = |program: &str, args: &[&str]| {
            let out = Command::new(program).args(args).arg(&made.0).output();
            out.is_ok_and(|out| out.status.success())
        };
        if !done("mkfs.fat", &["-F", "32"]) {
            eprintln!("skipped: no mkfs.fat here");
            return;
        }
        assert!(!has(&made.0, 0, LOADER).unwrap());
        let image = made.0.to_str().unwrap();
        let mtools = |program: &str, args: &[&str]| {
            let out = Command::new(program)
                .args(["-i", image])
                .args(args)
                .output();
            out.is_ok_and(|out| out.status.success())
        };
        if !mtools(
            "mmd",
            &["::/EFI", "::/EFI/Microsoft", "::/EFI/Microsoft/Boot"],
        ) {
            eprintln!("skipped: no mtools here");
            return;
        }
        assert!(!has(&made.0, 0, LOADER).unwrap());
        assert!(mtools("mcopy", &["/proc/self/exe", &format!("::{LOADER}")]));
        assert!(has(&made.0, 0, LOADER).unwrap());
    }
}
