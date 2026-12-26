//! A drive's list of partitions (GPT): read with `sfdisk`, changed on a copy, and written back.
//!
//! `sfdisk` never writes to the drive itself. It writes the main table's partitions and its header one after
//! the other, and in between Linux sees no partitions at all (`find_valid_gpt` in the kernel's
//! block/partitions/efi.c). So it works on a copy of the drive's first and last sectors, and what it changed
//! is written here: first the copy of the table at the drive's end, then the main one in a single write.
//! Whenever that is cut off, one whole table is there, and the main one is the old or the new: it changes within
//! 4 KiB, which drives write whole or not at all. (Drives with sectors of 4 KiB have its header in a sector of its
//! own. Cut off between the two, the firmware mends it at the next start from the one at the end.)

use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// The first and the last sector that partitions may have.
    pub first: u64,
    pub last: u64,
    /// Bytes in a sector.
    pub sector: u64,
    /// How many partitions it has room for.
    pub room: usize,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub number: u32,
    /// In sectors.
    pub start: u64,
    pub size: u64,
    /// What it is for: a UUID, in capitals.
    pub kind: String,
    pub uuid: String,
    pub name: String,
    pub attrs: String,
}

impl Entry {
    /// The first sector after it.
    pub fn end(&self) -> u64 {
        self.start + self.size
    }
}

/// Why a drive's table can't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unread {
    /// There is none.
    Missing,
    /// MBR, or one that is both.
    Old,
    Damaged(String),
}

#[derive(Deserialize)]
struct Dump {
    partitiontable: DumpedTable,
}

#[derive(Deserialize)]
struct DumpedTable {
    label: String,
    device: String,
    #[serde(default)]
    firstlba: u64,
    #[serde(default)]
    lastlba: u64,
    #[serde(default)]
    sectorsize: u64,
    /// Only when it isn't 128.
    #[serde(default, rename = "table-length")]
    length: Option<String>,
    #[serde(default)]
    partitions: Vec<DumpedEntry>,
}

#[derive(Deserialize)]
struct DumpedEntry {
    node: String,
    start: u64,
    size: u64,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    uuid: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    attrs: String,
}

/// `sector` is the drive's sector size, which a file can't tell.
pub fn read(drive: &Path, sector: u64) -> Result<Table, Unread> {
    let damaged = |why: String| Unread::Damaged(why);
    let output = sfdisk(sector)
        .arg("--json")
        .arg(drive)
        .output()
        .map_err(|e| damaged(format!("sfdisk: {e}")))?;
    let said = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(
            if said.contains("does not contain a recognized partition table") {
                Unread::Missing
            } else {
                damaged(said.trim().to_owned())
            },
        );
    }
    // The copy at the end is what an install that was cut off may have left half written. Everything reads the
    // main one then, and the next write mends it. Whatever else sfdisk has to say isn't for us to mend.
    const COPY: &str = "The backup GPT table is corrupt, but the primary appears OK";
    if let Some(line) = said
        .lines()
        .find(|line| !line.trim().is_empty() && !line.starts_with(COPY))
    {
        return Err(damaged(line.trim().to_owned()));
    }
    let dump: Dump =
        serde_json::from_slice(&output.stdout).map_err(|e| damaged(format!("sfdisk: {e}")))?;
    let table = dump.partitiontable;
    if table.label != "gpt" || is_hybrid(drive).map_err(|e| damaged(e.to_string()))? {
        return Err(Unread::Old);
    }
    let entries = table.partitions.into_iter().map(|entry| {
        let number = entry.node.strip_prefix(&table.device)?;
        Some(Entry {
            number: number.trim_start_matches('p').parse().ok()?,
            start: entry.start,
            size: entry.size,
            kind: entry.kind.to_uppercase(),
            uuid: entry.uuid.to_lowercase(),
            name: entry.name,
            attrs: entry.attrs,
        })
    });
    Ok(Table {
        first: table.firstlba,
        last: table.lastlba,
        sector: table.sectorsize,
        room: table
            .length
            .map_or(Some(128), |n| n.parse().ok())
            .unwrap_or(0),
        entries: entries
            .collect::<Option<_>>()
            .ok_or_else(|| damaged("sfdisk names a partition in another way".into()))?,
    })
}

/// The old kind of table, for programs that know no other, with somebody's start code.
pub fn first_sector(drive: &Path) -> std::io::Result<Vec<u8>> {
    let mut sector = vec![0; 512];
    File::open(drive)?.read_exact_at(&mut sector, 0)?;
    Ok(sector)
}

/// Whether the old kind of table has partitions too, instead of one that covers all.
fn is_hybrid(drive: &Path) -> std::io::Result<bool> {
    let sector = first_sector(drive)?;
    let entry = |n: usize| &sector[446 + 16 * n..462 + 16 * n];
    Ok(entry(0)[4] != 0xee || (1..4).any(|n| entry(n)[4] != 0))
}

/// The table in the words `sfdisk` takes back: `sfdisk DRIVE < file` restores it.
pub fn dump(drive: &Path, sector: u64) -> Result<Vec<u8>, String> {
    let output = sfdisk(sector).arg("--dump").arg(drive).output();
    checked(output).map(|output| output.stdout)
}

/// A partition to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct New {
    pub start: u64,
    pub size: u64,
    pub kind: &'static str,
    pub uuid: String,
    pub name: &'static str,
}

/// What to do to a table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    pub delete: Vec<u32>,
    pub add: Vec<New>,
    pub rename: Vec<(u32, &'static str)>,
}

/// One write to the drive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub at: u64,
    pub bytes: Vec<u8>,
}

/// Changes the table, if it is still `before`, and gives the new one. `aside` is a folder for the copy.
pub fn change(
    drive: &Path,
    before: &Table,
    change: &Change,
    aside: &Path,
) -> Result<Table, String> {
    let (pieces, after) = prepare(drive, before, change, aside)?;
    write(drive, &pieces).map_err(|e| format!("The list of partitions can't be written: {e}"))?;
    match read(drive, before.sector) {
        Ok(now) if now == after => Ok(after),
        now => Err(format!(
            "The list of partitions isn't as it was written: {now:?}"
        )),
    }
}

/// What to write for a change, in this order, and the table it makes. Writes nothing to the drive.
pub fn prepare(
    drive: &Path,
    before: &Table,
    change: &Change,
    aside: &Path,
) -> Result<(Vec<Piece>, Table), String> {
    let failed = |e: std::io::Error| format!("The list of partitions can't be read: {e}");
    let mut file = File::open(drive).map_err(failed)?;
    let size = file.seek(SeekFrom::End(0)).map_err(failed)?;
    // Everything before the first sector for partitions, and after the last.
    let head = before.first * before.sector;
    let tail = (before.last + 1) * before.sector;
    const MOST: u64 = 64 << 20;
    if tail >= size || head > MOST || size - tail > MOST {
        return Err("The list of partitions doesn't fit the drive".into());
    }
    let ends = |file: &File| -> std::io::Result<[Vec<u8>; 2]> {
        let part = |from: u64, to: u64| {
            let mut bytes = vec![0; usize::try_from(to - from).map_err(std::io::Error::other)?];
            file.read_exact_at(&mut bytes, from).map(|()| bytes)
        };
        Ok([part(0, head)?, part(tail, size)?])
    };
    let old = ends(&file).map_err(failed)?;

    let copy = aside.join("partitions.img");
    let made = (|| {
        let file = File::create(&copy)?;
        file.set_len(size)?;
        file.write_all_at(&old[0], 0)?;
        file.write_all_at(&old[1], tail)
    })();
    let result = made.map_err(failed).and_then(|()| {
        if read(&copy, before.sector).as_ref() != Ok(before) {
            return Err(
                "The drive's partitions changed since you chose. Look at them again".into(),
            );
        }
        apply(&copy, before.sector, change)?;
        let after = read(&copy, before.sector)
            .map_err(|e| format!("The new list of partitions can't be read: {e:?}"))?;
        if !is_only(before, change, &after) {
            return Err("The new list of partitions isn't what was asked for".into());
        }
        let mut new = File::open(&copy)
            .and_then(|file| ends(&file))
            .map_err(failed)?;
        // sfdisk writes the first sector as it thinks right.
        let sector = 512.min(old[0].len());
        new[0][..sector].copy_from_slice(&old[0][..sector]);
        let pieces = [(tail, &old[1], &new[1]), (0, &old[0], &new[0])];
        let pieces = pieces
            .iter()
            .filter_map(|(at, old, new)| piece(*at, old, new));
        Ok((pieces.collect(), after))
    });
    let _ = fs::remove_file(&copy);
    result
}

/// The changed part of `new`, in whole blocks of 4 KiB as drives write them.
fn piece(at: u64, old: &[u8], new: &[u8]) -> Option<Piece> {
    const BLOCK: u64 = 4096;
    let first = old.iter().zip(new).position(|(a, b)| a != b)? as u64;
    let last = old.iter().zip(new).rposition(|(a, b)| a != b)? as u64;
    let from = ((at + first) / BLOCK * BLOCK).max(at);
    let to = ((at + last) / BLOCK * BLOCK + BLOCK).min(at + new.len() as u64);
    Some(Piece {
        at: from,
        bytes: new[(from - at) as usize..(to - at) as usize].to_vec(),
    })
}

pub fn write(drive: &Path, pieces: &[Piece]) -> std::io::Result<()> {
    let file = OpenOptions::new().write(true).open(drive)?;
    for piece in pieces {
        file.write_all_at(&piece.bytes, piece.at)?;
        // The one has to be on the drive before the next is begun.
        file.sync_all()?;
    }
    Ok(())
}

fn apply(copy: &Path, sector: u64, change: &Change) -> Result<(), String> {
    if !change.delete.is_empty() {
        let numbers = change.delete.iter().map(ToString::to_string);
        checked(
            sfdisk(sector)
                .arg("--delete")
                .arg(copy)
                .args(numbers)
                .output(),
        )?;
    }
    if !change.add.is_empty() {
        let mut child = sfdisk(sector)
            .args(["--append", "--wipe", "never", "--wipe-partitions", "never"])
            .arg(copy)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("sfdisk: {e}"))?;
        let lines: String = change
            .add
            .iter()
            .map(|new| {
                format!(
                    "start={}, size={}, type={}, uuid={}, name=\"{}\"\n",
                    new.start, new.size, new.kind, new.uuid, new.name
                )
            })
            .collect();
        if let Some(mut stdin) = child.stdin.take() {
            // If it is gone already, its output says why.
            let _ = stdin.write_all(lines.as_bytes());
        }
        checked(child.wait_with_output())?;
    }
    for (number, name) in &change.rename {
        let mut label = sfdisk(sector);
        label.arg("--part-label").arg(copy);
        checked(label.args([&number.to_string(), *name]).output())?;
    }
    Ok(())
}

/// Whether `after` is `before` with this change and no other.
fn is_only(before: &Table, change: &Change, after: &Table) -> bool {
    let mut rest = after.clone();
    for new in &change.add {
        let made = rest.entries.iter().position(|entry| {
            (entry.start, entry.size, &*entry.kind) == (new.start, new.size, new.kind)
                && entry.uuid == new.uuid
                && entry.name == new.name
        });
        match made {
            Some(made) => rest.entries.remove(made),
            None => return false,
        };
    }
    let mut asked = before.clone();
    asked
        .entries
        .retain(|entry| !change.delete.contains(&entry.number));
    for (number, name) in &change.rename {
        for entry in asked.entries.iter_mut().filter(|e| e.number == *number) {
            entry.name = (*name).into();
        }
    }
    rest == asked
}

fn sfdisk(sector: u64) -> Command {
    let mut command = Command::new("sfdisk");
    command
        .env("LC_ALL", "C")
        .args(["--no-reread", "--no-tell-kernel", "--sector-size"])
        .arg(sector.to_string());
    command
}

fn checked(output: std::io::Result<Output>) -> Result<Output, String> {
    let output = output.map_err(|e| format!("sfdisk: {e}"))?;
    if output.status.success() {
        return Ok(output);
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(format!("sfdisk: {}", error.trim()))
}
