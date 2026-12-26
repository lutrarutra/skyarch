//! pacman's log: what the last update changed, and what was updated since the computer or the session began. It tells
//! of every program that installs packages, also of one in a terminal.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use skyarch_packages::plan;
use skyarch_system::updates::{Anew, Item, Last};

pub const FILE: &str = "/var/log/pacman.log";
/// How much of its end is read: several large updates.
const READ: u64 = 512 << 10;

/// What the end of the log says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Log {
    /// The updated packages, with when.
    updated: Vec<(i64, Item)>,
    /// Where the last transaction that updated something begins in them.
    last: usize,
    /// When packages were last changed to the end.
    pub completed: Option<i64>,
}

impl Log {
    /// Empty where there is none, or it can't be read.
    pub fn read(file: &Path) -> Log {
        let read = || -> std::io::Result<Vec<u8>> {
            let mut file = File::open(file)?;
            let long = file.metadata()?.len();
            file.seek(SeekFrom::Start(long.saturating_sub(READ)))?;
            let mut end = Vec::new();
            file.take(READ).read_to_end(&mut end)?;
            Ok(end)
        };
        Log::of(&String::from_utf8_lossy(&read().unwrap_or_default()))
    }

    fn of(text: &str) -> Log {
        let mut log = Log::default();
        let mut begins = true;
        for line in text.lines() {
            let Some((at, said)) = line
                .strip_prefix('[')
                .and_then(|line| line.split_once("] [ALPM] "))
            else {
                continue;
            };
            let Ok(at) = jiff::fmt::strtime::parse("%Y-%m-%dT%H:%M:%S%z", at)
                .and_then(|time| time.to_timestamp())
            else {
                continue;
            };
            let at = at.as_second();
            match said {
                "transaction started" => begins = true,
                "transaction completed" => log.completed = Some(at),
                _ => {}
            }
            if let Some(item) = updated(said) {
                if std::mem::take(&mut begins) {
                    log.last = log.updated.len();
                }
                log.updated.push((at, item));
            }
        }
        log
    }

    /// The last update.
    pub fn last(&self) -> Option<Last> {
        let last = &self.updated[self.last..];
        let (at, _) = last.last()?;
        Some(Last {
            at: *at,
            items: last.iter().map(|(_, item)| item.clone()).collect(),
        })
    }

    /// What has to start anew for the new versions, in a session since `session` on a computer that runs since
    /// `computer`.
    pub fn anew(&self, computer: i64, session: i64) -> Anew {
        let needs = self
            .updated
            .iter()
            .map(|(at, item)| match plan::anew(&item.name) {
                Some(plan::Anew::Computer) if *at >= computer => Anew::Computer,
                Some(plan::Anew::Session) if *at >= session.max(computer) => Anew::Session,
                _ => Anew::Nothing,
            });
        needs.max().unwrap_or_default()
    }
}

/// `upgraded linux (6.1-1 -> 6.2-1)`.
fn updated(said: &str) -> Option<Item> {
    let (name, versions) = said.strip_prefix("upgraded ")?.split_once(" (")?;
    let (from, to) = versions.strip_suffix(')')?.split_once(" -> ")?;
    Some(Item {
        name: name.into(),
        from: from.into(),
        to: to.into(),
        ..Item::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "\
[2026-12-20T10:00:00+0100] [ALPM] transaction started
[2026-12-20T10:00:01+0100] [ALPM] upgraded linux-asahi (6.1-1 -> 6.2-1)
[2026-12-20T10:00:02+0100] [ALPM] transaction completed
[2026-12-24T10:00:00+0100] [PACMAN] Running 'pacman -Syu'
[2026-12-24T10:00:01+0100] [ALPM] transaction started
[2026-12-24T10:00:02+0100] [ALPM] upgraded skyarch-git (1-1 -> 2-1)
[2026-12-24T10:00:02+0100] [ALPM-SCRIPTLET] upgraded x (1 -> 2)
[2026-12-24T10:00:03+0100] [ALPM] upgraded vlc (3-1 -> 3-2)
[2026-12-24T10:00:04+0100] [ALPM] transaction completed
[2026-12-24T11:00:00+0100] [ALPM] transaction started
[2026-12-24T11:00:01+0100] [ALPM] installed gimp (3-1)
[2026-12-24T11:00:02+0100] [ALPM] reinstalled linux-asahi (6.2-1)
[2026-12-24T11:00:03+0100] [ALPM] transaction completed
nonsense
";
    /// 2026-12-20 10:00 and 2026-12-24 10:00 there.
    const FIRST: i64 = 1_797_757_200;
    const SECOND: i64 = FIRST + 4 * 86400;

    #[test]
    fn the_last_update_is_the_last_that_changed_versions() {
        let log = Log::of(LOG);
        let last = log.last().unwrap();
        assert_eq!(last.at, SECOND + 3);
        let names: Vec<&str> = last.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["skyarch-git", "vlc"]);
        assert_eq!((&*last.items[1].from, &*last.items[1].to), ("3-1", "3-2"));
        assert_eq!(log.completed, Some(SECOND + 3603));
        assert_eq!(Log::of("").last(), None);
        assert_eq!(Log::read(Path::new("/nowhere")), Log::default());
    }

    #[test]
    fn what_runs_from_before_an_update_has_to_start_anew() {
        let log = Log::of(LOG);
        // The computer runs since before all of it, the session too.
        assert_eq!(log.anew(FIRST - 1, FIRST - 1), Anew::Computer);
        // It was started since the kernel came, but not since skyarch did.
        assert_eq!(log.anew(FIRST + 60, FIRST + 90), Anew::Session);
        // The person signed in again.
        assert_eq!(log.anew(FIRST + 60, SECOND + 60), Anew::Nothing);
        assert_eq!(log.anew(SECOND + 60, SECOND + 90), Anew::Nothing);
    }
}
