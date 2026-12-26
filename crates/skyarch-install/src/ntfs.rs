//! The names in the top folder of an NTFS file system, to tell the partition Windows is on from one with files.
//!
//! Only reads, and mounts nothing: mounting can change a file system that Windows left asleep. What isn't
//! understood is an error, and whoever asks takes that for "may be Windows".

use std::fs::File;
use std::io::{Error, Result};
use std::os::unix::fs::FileExt;
use std::path::Path;

/// The top folder's record in the table of files.
const TOP: u64 = 5;
const MOST: u64 = 16 << 20;

/// The names in the top folder.
pub fn top_folder(device: &Path) -> Result<Vec<String>> {
    let file = File::open(device)?;
    let mut boot = [0; 512];
    file.read_exact_at(&mut boot, 0)?;
    if &boot[3..11] != b"NTFS    " {
        return Err(odd("it isn't NTFS"));
    }
    let sector = u64::from(u16_at(&boot, 11)?);
    let cluster = match boot[13] {
        n @ 1..=128 => sector * u64::from(n),
        // Larger ones, as a power of two.
        n @ 244..=255 => sector << (256 - u32::from(n)),
        _ => return Err(odd("its cluster size")),
    };
    // A count of clusters, or as a negative number a power of two in bytes.
    let size = |n: u8| match n.cast_signed() {
        n @ 1.. => Ok(u64::from(n.unsigned_abs()) * cluster),
        n @ -31..=-9 => Ok(1 << n.unsigned_abs()),
        _ => Err(odd("a size")),
    };
    let (record, block) = (size(boot[64])?, size(boot[68])?);
    if !(256..=4096).contains(&sector) || record > MOST || block > MOST {
        return Err(odd("its sizes"));
    }
    // The table's first records are in one piece, at the place the first sector names.
    let table = u64_at(&boot, 48)?
        .checked_mul(cluster)
        .ok_or_else(|| odd("a place"))?;
    let top = blocks(&file, table.saturating_add(TOP * record), record, b"FILE")?;

    let mut names = Vec::new();
    let mut blocks_of = Vec::new();
    let mut is_large = None;
    let mut at = usize::from(u16_at(&top, 20)?);
    loop {
        let kind = u32_at(&top, at)?;
        if kind == 0xffff_ffff {
            break;
        }
        let length = u32_at(&top, at + 4)? as usize;
        let attribute = part(&top, at, length)?;
        if length < 24 {
            return Err(odd("an attribute"));
        }
        let is_apart = attribute[8] != 0;
        match (kind, is_apart) {
            // The list of attributes in other records: the names may be there.
            (0x20, _) => return Err(odd("a folder in several records")),
            // $INDEX_ROOT
            (0x90, false) => {
                let content = part(
                    attribute,
                    usize::from(u16_at(attribute, 20)?),
                    u32_at(attribute, 16)? as usize,
                )?;
                is_large = Some(u32_at(content, 28)? & 1 == 1);
                entries(content, 16, &mut names)?;
            }
            // $INDEX_ALLOCATION
            (0xa0, true) => {
                let runs = usize::from(u16_at(attribute, 32)?);
                let used = u64_at(attribute, 48)?;
                if used > MOST {
                    return Err(odd("a very large folder"));
                }
                let mut left = used;
                for (from, clusters) in
                    runs_of(part(attribute, runs, length.saturating_sub(runs))?)?
                {
                    let bytes = (clusters.checked_mul(cluster)).ok_or_else(|| odd("a run"))?;
                    let start = from.checked_mul(cluster).ok_or_else(|| odd("a run"))?;
                    for at in 0..bytes.min(left) / block {
                        blocks_of.push(start.saturating_add(at * block));
                    }
                    left -= bytes.min(left);
                }
                if left > 0 {
                    return Err(odd("a folder that ends early"));
                }
            }
            _ => {}
        }
        at += length;
    }
    if is_large.is_none() || is_large == Some(true) && blocks_of.is_empty() {
        return Err(odd("no list of names"));
    }
    for at in blocks_of {
        // One that isn't used any more has no names, and may have never been written.
        let mut first = [0; 4];
        file.read_exact_at(&mut first, at)?;
        if first != [0; 4] {
            entries(&blocks(&file, at, block, b"INDX")?, 24, &mut names)?;
        }
    }
    Ok(names)
}

/// A record or block, with the last two bytes of each 512 put back from where NTFS keeps them.
fn blocks(file: &File, at: u64, size: u64, sign: &[u8; 4]) -> Result<Vec<u8>> {
    let mut bytes = vec![0; usize::try_from(size).map_err(Error::other)?];
    file.read_exact_at(&mut bytes, at)?;
    if &bytes[..4] != sign {
        return Err(odd("a record"));
    }
    let (list, count) = (usize::from(u16_at(&bytes, 4)?), u16_at(&bytes, 6)?);
    let mark = u16_at(&bytes, list)?;
    for n in 1..usize::from(count) {
        let end = n * 512 - 2;
        if u16_at(&bytes, end)? != mark {
            return Err(odd("a record that was only half written"));
        }
        let was = u16_at(&bytes, list + 2 * n)?;
        bytes[end..end + 2].copy_from_slice(&was.to_le_bytes());
    }
    Ok(bytes)
}

/// The names in a list, whose header is at `header`.
fn entries(bytes: &[u8], header: usize, names: &mut Vec<String>) -> Result<()> {
    let mut at = header + u32_at(bytes, header)? as usize;
    let end = header + u32_at(bytes, header + 4)? as usize;
    while at < end {
        let length = usize::from(u16_at(bytes, at + 8)?);
        let is_last = u16_at(bytes, at + 12)? & 2 != 0;
        if is_last {
            return if at + length == end {
                Ok(())
            } else {
                Err(odd("a list's end"))
            };
        }
        let entry = part(bytes, at, length)?;
        let letters = usize::from(*entry.get(80).ok_or_else(|| odd("a name"))?);
        let name: Vec<u16> = part(entry, 82, 2 * letters)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .collect();
        names.push(String::from_utf16_lossy(&name));
        at += length.max(16);
    }
    Err(odd("a list without an end"))
}

/// Where something is, in clusters: the start and the length of each piece.
fn runs_of(bytes: &[u8]) -> Result<Vec<(u64, u64)>> {
    let mut runs = Vec::new();
    let (mut at, mut from) = (0, 0i64);
    loop {
        let head = *bytes.get(at).ok_or_else(|| odd("runs"))?;
        if head == 0 {
            return Ok(runs);
        }
        let (length, place) = (usize::from(head & 15), usize::from(head >> 4));
        if !(1..=8).contains(&length) || !(1..=8).contains(&place) {
            return Err(odd("a run"));
        }
        let mut clusters = [0; 8];
        clusters[..length].copy_from_slice(part(bytes, at + 1, length)?);
        let moved = part(bytes, at + 1 + length, place)?;
        // Counted from the one before, and that can be backwards.
        let sign = if moved[place - 1] & 0x80 == 0 {
            0
        } else {
            0xff
        };
        let mut by = [sign; 8];
        by[..place].copy_from_slice(moved);
        from = from
            .checked_add(i64::from_le_bytes(by))
            .ok_or_else(|| odd("a run"))?;
        let start = u64::try_from(from).map_err(Error::other)?;
        runs.push((start, u64::from_le_bytes(clusters)));
        at += 1 + length + place;
    }
}

fn odd(what: &str) -> Error {
    Error::other(format!("NTFS: {what} isn't as expected"))
}

fn part(bytes: &[u8], at: usize, length: usize) -> Result<&[u8]> {
    at.checked_add(length)
        .and_then(|end| bytes.get(at..end))
        .ok_or_else(|| odd("a length"))
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16> {
    part(bytes, at, 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    part(bytes, at, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn u64_at(bytes: &[u8], at: usize) -> Result<u64> {
    let low = u64::from(u32_at(bytes, at)?);
    Ok(low | u64::from(u32_at(bytes, at + 4)?) << 32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
        bytes[at..at + value.len()].copy_from_slice(value);
    }

    /// Entries of a list, with its end.
    fn list(names: &[&str]) -> Vec<u8> {
        let mut all = Vec::new();
        for name in names {
            let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let length = (82 + name.len()).next_multiple_of(8);
            let mut entry = vec![0; length];
            put(&mut entry, 8, &(length as u16).to_le_bytes());
            entry[80] = (name.len() / 2) as u8;
            put(&mut entry, 82, &name);
            all.extend(entry);
        }
        let mut last = [0; 16];
        put(&mut last, 8, &[16]);
        put(&mut last, 12, &[2]);
        all.extend(last);
        all
    }

    /// Swaps the last bytes of each 512 as NTFS does.
    fn seal(bytes: &mut [u8], list: usize) {
        let count = bytes.len() / 512;
        put(bytes, 4, &(list as u16).to_le_bytes());
        put(bytes, 6, &(count as u16 + 1).to_le_bytes());
        put(bytes, list, &[7, 7]);
        for n in 1..=count {
            let was = [bytes[n * 512 - 2], bytes[n * 512 - 1]];
            put(bytes, list + 2 * n, &was);
            put(bytes, n * 512 - 2, &[7, 7]);
        }
    }

    /// The least that has a top folder: some names in the record, others in a block of its own.
    pub fn image(inside: &[&str], apart: &[&str]) -> Vec<u8> {
        let mut disk = vec![0; 64 * 4096];
        put(&mut disk, 3, b"NTFS    ");
        put(&mut disk, 11, &512u16.to_le_bytes());
        disk[13] = 8;
        put(&mut disk, 48, &4u64.to_le_bytes());
        disk[64] = 0xf6; // 1024 bytes
        disk[68] = 1;

        let mut record = vec![0; 1024];
        put(&mut record, 0, b"FILE");
        put(&mut record, 20, &[56]);
        let names = list(inside);
        let content = 32 + names.len();
        let length = (24 + content).next_multiple_of(8);
        let mut root = vec![0; length];
        put(&mut root, 0, &[0x90]);
        put(&mut root, 4, &(length as u32).to_le_bytes());
        put(&mut root, 16, &(content as u32).to_le_bytes());
        put(&mut root, 20, &[24]);
        put(&mut root, 24 + 16, &[16]);
        put(&mut root, 24 + 20, &(16 + names.len() as u32).to_le_bytes());
        root[24 + 28] = u8::from(!apart.is_empty());
        put(&mut root, 24 + 32, &names);
        put(&mut record, 56, &root);
        let mut at = 56 + length;
        if !apart.is_empty() {
            let mut more = vec![0; 80];
            put(&mut more, 0, &[0xa0]);
            put(&mut more, 4, &[80]);
            more[8] = 1;
            put(&mut more, 32, &[64]);
            put(&mut more, 48, &8192u64.to_le_bytes());
            // One cluster at 20, and one at 10, counted back from there.
            put(&mut more, 64, &[0x11, 1, 20, 0x11, 1, 0xf6, 0]);
            put(&mut record, at, &more);
            at += 80;
            for (cluster, name) in [20, 10].into_iter().zip(apart) {
                let mut block = vec![0; 4096];
                put(&mut block, 0, b"INDX");
                let names = list(&[name]);
                put(&mut block, 24, &[40]);
                put(&mut block, 28, &(40 + names.len() as u32).to_le_bytes());
                put(&mut block, 64, &names);
                seal(&mut block, 40);
                put(&mut disk, cluster * 4096, &block);
            }
        }
        put(&mut record, at, &[0xff; 4]);
        seal(&mut record, 48 - 40 + 40);
        put(&mut disk, 4 * 4096 + 5 * 1024, &record);
        disk
    }

    fn names_in(bytes: &[u8], name: &str) -> Result<Vec<String>> {
        let path = std::env::temp_dir().join(format!("skyarch-ntfs-{name}-{}", std::process::id()));
        std::fs::write(&path, bytes)?;
        let names = top_folder(&path);
        std::fs::remove_file(&path)?;
        names
    }

    #[test]
    fn the_names_are_read_from_both_places() {
        let small = image(&["$MFT", "Photos"], &[]);
        assert_eq!(names_in(&small, "small").unwrap(), ["$MFT", "Photos"]);
        let large = image(&["$MFT"], &["Users", "Windows"]);
        assert_eq!(
            names_in(&large, "large").unwrap(),
            ["$MFT", "Users", "Windows"]
        );
    }

    #[test]
    fn what_isnt_understood_is_never_an_empty_folder() {
        assert!(names_in(&[0; 4096], "zeros").is_err());
        let good = image(&["Windows"], &["Users"]);
        // Whatever byte of its first sector or its record is wrong: no panic, and never fewer names.
        let record = 4 * 4096 + 5 * 1024;
        for at in (0..80).chain(record..record + 300) {
            for value in [0, 1, 0x7f, 0xff] {
                let mut bad = good.clone();
                bad[at] = value;
                if let Ok(names) = names_in(&bad, "bad") {
                    assert!(
                        names.len() >= 2 || names.iter().any(|n| n != "Users"),
                        "{at}: {names:?}"
                    );
                }
            }
        }
        assert!(names_in(&good[..record + 512], "short").is_err());
    }

    /// With the programs of ntfs-3g, where they are.
    #[test]
    fn a_real_file_system_is_read_too() {
        let path = std::env::temp_dir().join(format!("skyarch-ntfs-real-{}", std::process::id()));
        let run = |program: &str, args: &[&str]| {
            let out = Command::new(program).args(args).output();
            out.is_ok_and(|out| out.status.success())
        };
        for cluster in ["4096", "512", "65536"] {
            File::create(&path).unwrap().set_len(64 << 20).unwrap();
            let image = path.to_str().unwrap();
            if !run("mkntfs", &["-F", "-Q", "-c", cluster, image]) {
                eprintln!("skipped: no mkntfs here");
                break;
            }
            assert!(!top_folder(&path).unwrap().contains(&"Windows".into()));
            for n in 0..60 {
                let name = format!("a file with a longer name {n}");
                assert!(run("ntfscp", &[image, "/etc/hostname", &name]));
            }
            assert!(run("ntfscp", &[image, "/etc/hostname", "Windows"]));
            let names = top_folder(&path).unwrap();
            assert!(
                names.contains(&"Windows".into()) && names.len() > 60,
                "{names:?}"
            );
        }
        let _ = std::fs::remove_file(&path);
    }
}
