//! The numbers of requests and approvals. No other run of the daemon gives the same ones: whoever
//! kept a number while the daemon was started again (the shell its chats, the audit log everything)
//! would else take another request for the one it knows.
//!
//! A number is the time, in seconds since 1970, or one more than the last where that is as much, as
//! after another in the same second or once the clock was set back. The last is noted in a file for
//! the next run before it is given. Without a file that can be used the time alone has to do: the
//! daemon works all the same, and only a run that gave more numbers than it lasted seconds, or a
//! clock set back, could make two the same. The file is made good with the next number.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// The least of them, where a clock begins at 1970: past what a daemon gave that counted from 1 in
/// each run.
const FIRST: u32 = 1 << 20;

/// The file, in the folder of the audit log.
const FILE: &str = "numbers";

#[derive(Debug)]
struct Numbers {
    /// Where the next is noted; None in tests, which count from 1.
    file: Option<PathBuf>,
    /// The run's first number: its mark.
    run: u32,
    /// The least that wasn't given.
    next: u32,
    /// The last couldn't be noted, and it was said.
    unnoted: bool,
}

static NUMBERS: Mutex<Numbers> = Mutex::new(Numbers {
    file: None,
    run: 1,
    next: 1,
    unnoted: false,
});

fn numbers() -> MutexGuard<'static, Numbers> {
    NUMBERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Begins this run's numbers, noted in `folder`. To be called once no other daemon runs, and before
/// anything is numbered.
pub fn start(folder: &Path) {
    *numbers() = Numbers::open(folder.join(FILE), now());
}

/// The next number.
pub fn next() -> u32 {
    numbers().next(now())
}

/// What tells this run from every other.
pub fn run() -> u32 {
    numbers().run
}

fn now() -> u32 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| u32::try_from(d.as_secs()).unwrap_or_default())
}

impl Numbers {
    /// Takes the run's mark at the time `now`.
    fn open(file: PathBuf, now: u32) -> Numbers {
        let next = noted(&file).unwrap_or_else(|e| {
            eprintln!(
                "skyarchd: {}: {e}; the requests are numbered by the time",
                file.display()
            );
            FIRST
        });
        let mut numbers = Numbers {
            file: Some(file),
            run: 0,
            next,
            unnoted: false,
        };
        numbers.run = numbers.next(now);
        numbers
    }

    fn next(&mut self, now: u32) -> u32 {
        let by_time = now.max(FIRST);
        let mut number = self.next;
        if self.file.is_some() {
            number = number.max(by_time);
        }
        // Used up, which a file can say that was damaged.
        if number == u32::MAX {
            eprintln!("skyarchd: the requests' numbers are used up: they go on from the time");
            number = by_time.min(u32::MAX - 1);
        }
        self.next = number + 1;
        if let Some(file) = &self.file {
            match note(file, self.next) {
                Ok(()) => self.unnoted = false,
                Err(_) if self.unnoted => {}
                Err(e) => {
                    self.unnoted = true;
                    eprintln!(
                        "skyarchd: cannot note the requests' numbers in {}: {e}; they are kept in \
                         memory",
                        file.display()
                    );
                }
            }
        }
        number
    }
}

/// The least number that no earlier run gave, as `file` says.
fn noted(file: &Path) -> io::Result<u32> {
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        // The first run.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(FIRST),
        Err(e) => return Err(e),
    };
    match text.trim().parse() {
        Ok(next) if next > 0 => Ok(next),
        _ => Err(io::Error::other("it doesn't say a number")),
    }
}

/// Notes in `file` that the next run's numbers begin at `next`. It isn't waited for until it is on
/// the disk: it outlives this process as it is, and a power cut takes longer than the seconds that
/// the time then gives.
fn note(file: &Path, next: u32) -> io::Result<()> {
    // Beside it and then in its place: never half written.
    let new = file.with_extension("new");
    fs::write(&new, format!("{next}\n"))?;
    fs::rename(&new, file)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A time of these tests, in seconds since 1970.
    const NOW: u32 = 1_798_000_000;

    fn file(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("skyarchd-numbers-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder.join(FILE)
    }

    fn remove(file: &Path) {
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    /// The mark of a run begun at `now`, and `count` numbers after it.
    fn run(file: &Path, now: u32, count: u32) -> Vec<u32> {
        let mut run = Numbers::open(file.to_owned(), now);
        let mut given = vec![run.run];
        given.extend((0..count).map(|_| run.next(now)));
        given
    }

    #[test]
    fn no_two_runs_give_the_same_number() {
        let file = file("runs");
        let mut given = HashSet::new();
        // Many in one second, runs in the same second, a clock set back, and one that begins at 1970.
        for (now, count) in [
            (NOW, 3000),
            (NOW, 0),
            (NOW, 1),
            (NOW + 1, 5),
            (NOW - 86_400, 7),
            (0, 2),
            (NOW + 86_400, 2),
        ] {
            for number in run(&file, now, count) {
                assert!(
                    number >= FIRST,
                    "a daemon that counted from 1 gave {number}"
                );
                assert!(given.insert(number), "{number} was given twice");
            }
        }
        remove(&file);
    }

    #[test]
    fn a_clock_that_begins_at_1970_gives_none_of_an_older_daemons() {
        let file = file("clock");
        assert_eq!(run(&file, 0, 1), [FIRST, FIRST + 1]);
        assert_eq!(run(&file, 5, 0), [FIRST + 2]);
        remove(&file);
    }

    #[test]
    fn a_file_that_cant_be_used_is_made_good() {
        let file = file("broken");
        let max = u32::MAX.to_string();
        let broken: [&[u8]; 9] = [
            b"",
            b"?",
            b"\xff\xfe\x00",
            b"0",
            b"-5",
            b"12.5",
            b"99999999999999999999",
            // Used up.
            max.as_bytes(),
            b"17 98",
        ];
        let mut given = HashSet::new();
        for (n, says) in broken.into_iter().enumerate() {
            fs::write(&file, says).unwrap();
            let now = NOW + 60 * n as u32;
            let first = run(&file, now, 3);
            assert_eq!(first, [now, now + 1, now + 2, now + 3], "{says:?}");
            // Noted again: the next goes on from there, though it is the same second.
            let second = run(&file, now, 1);
            assert_eq!(second, [now + 4, now + 5], "{says:?}");
            for number in first.into_iter().chain(second) {
                assert!(given.insert(number), "{number} was given twice");
            }
        }
        remove(&file);
    }

    #[test]
    fn the_last_number_there_is_isnt_the_end() {
        let file = file("last");
        fs::write(&file, (u32::MAX - 2).to_string()).unwrap();
        assert_eq!(
            run(&file, NOW, 3),
            [u32::MAX - 2, u32::MAX - 1, NOW, NOW + 1]
        );
        assert_eq!(run(&file, NOW, 0), [NOW + 2]);
        remove(&file);
    }

    #[test]
    fn a_file_that_cant_be_read_doesnt_stop_the_daemon() {
        let file = file("unreadable");
        // A folder in its place, which can't be read or replaced: whoever runs the test.
        fs::create_dir_all(file.join("in the way")).unwrap();
        assert_eq!(run(&file, NOW, 1), [NOW, NOW + 1]);
        assert_eq!(run(&file, NOW + 9, 1), [NOW + 9, NOW + 10]);
        fs::remove_dir_all(&file).unwrap();
        assert_eq!(run(&file, NOW + 20, 0), [NOW + 20]);
        // One that isn't ours to read is replaced.
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(run(&file, NOW + 40, 0)[0] >= NOW + 40);
        assert_eq!(noted(&file).unwrap(), NOW + 41);
        remove(&file);
    }

    #[test]
    fn a_run_goes_on_when_it_cant_note_any_more() {
        let file = file("unnoted");
        let mut run = Numbers::open(file.clone(), NOW);
        assert_eq!((run.run, run.next(NOW)), (NOW, NOW + 1));
        remove(&file);
        assert_eq!((run.next(NOW), run.next(NOW)), (NOW + 2, NOW + 3));
        assert!(run.unnoted);
        // It can again: noted with the next.
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        assert_eq!(run.next(NOW), NOW + 4);
        assert!(!run.unnoted);
        assert_eq!(noted(&file).unwrap(), NOW + 5);
        remove(&file);
        // A daemon that begins without a place for the file.
        assert_eq!(Numbers::open(file, NOW + 30).run, NOW + 30);
    }
}
