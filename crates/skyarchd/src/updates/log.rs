//! pacman's log: what the last update changed, what was updated since the computer began, and whether the last change was
//! done to the end. It tells of every program that changes packages, also of one in a terminal.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use skyarch_system::updates::{Item, Last};

pub const FILE: &str = "/var/log/pacman.log";
/// How much of its end is read: several large updates.
const READ: u64 = 512 << 10;

/// What the end of the log says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Log {
    /// The packages that are of another version since, with when.
    updated: Vec<(i64, Item)>,
    /// Where the last transaction that updated something begins in them.
    last: usize,
    /// When packages were last changed to the end.
    pub completed: Option<i64>,
    /// When the last change of packages began, if it has no end or a bad one.
    pub broke_off: Option<i64>,
    /// The images that the computer starts with (the initramfs) whose last making failed.
    pub images: Vec<Image>,
}

/// One of them, as mkinitcpio tells of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Image {
    /// Empty where mkinitcpio didn't come to name it.
    pub file: PathBuf,
    /// When it last said something about it.
    pub at: i64,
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
        let mut making = Making::default();
        for line in text.lines() {
            let Some((at, (who, said))) = line
                .strip_prefix('[')
                .and_then(|line| line.split_once("] ["))
                .and_then(|(at, line)| Some((at, line.split_once("] ")?)))
            else {
                continue;
            };
            let Ok(at) = jiff::fmt::strtime::parse("%Y-%m-%dT%H:%M:%S%z", at)
                .and_then(|time| time.to_timestamp())
            else {
                continue;
            };
            let at = at.as_second();
            if who == "ALPM-SCRIPTLET" {
                making.hears(at, said, &mut log.images);
                continue;
            }
            making.ends(&mut log.images);
            if who != "ALPM" {
                continue;
            }
            match said {
                "transaction started" => {
                    begins = true;
                    log.broke_off = Some(at);
                }
                "transaction completed" => {
                    log.completed = Some(at);
                    log.broke_off = None;
                }
                _ => {}
            }
            if let Some(item) = updated(said) {
                if std::mem::take(&mut begins) {
                    log.last = log.updated.len();
                }
                log.updated.push((at, item));
            }
        }
        making.ends(&mut log.images);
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

    /// The packages that were updated from `since` until `now`. One of later is of a time when the clock was another: a
    /// computer whose own clock is behind would else find the updates from before it was started.
    pub fn since(&self, since: i64, now: i64) -> impl Iterator<Item = &Item> {
        let within = move |at: i64| (since..=now).contains(&at);
        self.updated
            .iter()
            .filter(move |(at, _)| within(*at))
            .map(|(_, item)| item)
    }
}

/// The image that mkinitcpio is at.
#[derive(Default)]
struct Making {
    /// What it was called with, which it says before it begins.
    file: PathBuf,
    /// When it last said something, once it has begun, and whether it is done.
    begun: Option<(i64, bool)>,
}

impl Making {
    fn hears(&mut self, at: i64, said: &str, failed: &mut Vec<Image>) {
        let said = said.trim();
        if said.starts_with("==> Building image from preset:") {
            self.ends(failed);
        } else if let Some(options) = said.strip_prefix("-> -k ") {
            self.ends(failed);
            let mut words = options.split_whitespace();
            // `-g` names a plain image, `-U` one with the kernel in it.
            let named = words.any(|word| ["-g", "-U"].contains(&word));
            self.file = words.next().filter(|_| named).unwrap_or_default().into();
        } else if said.starts_with("==> Starting build:") {
            // Where its options aren't told, the one before is at its end here.
            if self.begun.is_some() {
                self.ends(failed);
            }
            self.begun = Some((at, false));
        } else if let Some((when, done)) = &mut self.begun {
            *when = at;
            if said.ends_with("image generation successful") && !said.contains("CPIO image") {
                *done = true;
            } else if said.starts_with("==> ERROR:") || said.contains("errors were encountered") {
                *done = false;
            }
        }
    }

    /// Whatever comes now isn't of this image.
    fn ends(&mut self, failed: &mut Vec<Image>) {
        let file = std::mem::take(&mut self.file);
        if let Some((at, done)) = self.begun.take() {
            failed.retain(|image| image.file != file);
            if !done {
                failed.push(Image { file, at });
            }
        }
    }
}

/// `upgraded linux (6.1-1 -> 6.2-1)`, and the same of `downgraded`.
fn updated(said: &str) -> Option<Item> {
    let said = said
        .strip_prefix("upgraded ")
        .or_else(|| said.strip_prefix("downgraded "))?;
    let (name, versions) = said.split_once(" (")?;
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
[2026-12-24T10:00:03+0100] [ALPM] downgraded vlc (3-2 -> 3-1)
[2026-12-24T10:00:04+0100] [ALPM] transaction completed
[2026-12-24T11:00:00+0100] [ALPM] transaction started
[2026-12-24T11:00:01+0100] [ALPM] installed gimp (3-1)
[2026-12-24T11:00:02+0100] [ALPM] reinstalled linux-asahi (6.2-1)
[2026-12-24T11:00:03+0100] [ALPM] transaction completed
nonsense
[] [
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
        assert_eq!((&*last.items[1].from, &*last.items[1].to), ("3-2", "3-1"));
        assert_eq!((log.completed, log.broke_off), (Some(SECOND + 3603), None));
        assert_eq!(Log::of("").last(), None);
        assert_eq!(Log::read(Path::new("/nowhere")), Log::default());
    }

    #[test]
    fn what_was_updated_since_is_known_by_the_time() {
        let log = Log::of(LOG);
        let names =
            |since, now| -> Vec<&str> { log.since(since, now).map(|item| &*item.name).collect() };
        assert_eq!(
            names(FIRST, SECOND + 60),
            ["linux-asahi", "skyarch-git", "vlc"]
        );
        assert_eq!(names(FIRST + 60, SECOND + 60), ["skyarch-git", "vlc"]);
        assert!(names(SECOND + 60, SECOND + 90).is_empty());
        // The clock is five hours behind just after the start.
        assert!(names(SECOND - 18_000, SECOND - 17_900).is_empty());
    }

    #[test]
    fn a_change_without_a_good_end_broke_off() {
        let begun = LOG.lines().take(6).collect::<Vec<_>>().join("\n");
        assert_eq!(Log::of(&begun).broke_off, Some(SECOND + 1));
        let end = |how: &str| {
            let line = format!("{begun}\n[2026-12-24T10:00:05+0100] [ALPM] transaction {how}\n");
            Log::of(&line).broke_off
        };
        assert_eq!(end("failed"), Some(SECOND + 1));
        assert_eq!(end("interrupted"), Some(SECOND + 1));
        assert_eq!(end("completed"), None);
    }

    /// What mkinitcpio writes for two images, the second of which `ends` so.
    fn images(ends: &[&str]) -> Log {
        let mut said = vec![
            "==> Building image from preset: /etc/mkinitcpio.d/linux.preset: 'default'",
            "  -> -k /boot/vmlinuz-linux -g /boot/initramfs-linux.img",
            "==> Starting build: '6.2-1'",
            "==> WARNING: Possibly missing firmware for module: 'xhci_pci'",
            "  -> Early uncompressed CPIO image generation successful",
            "==> Initcpio image generation successful",
            "==> Building image from preset: /etc/mkinitcpio.d/linux.preset: 'fallback'",
            "  -> -k /boot/vmlinuz-linux -g /boot/initramfs-linux-fallback.img -S autodetect",
            "==> Starting build: '6.2-1'",
        ];
        said.extend(ends);
        let mut text = String::from(
            "[2026-12-20T10:00:00+0100] [ALPM] running '90-mkinitcpio-install.hook'...\n",
        );
        for line in said {
            text += &format!("[2026-12-20T10:00:01+0100] [ALPM-SCRIPTLET] {line}\n");
        }
        Log::of(&text)
    }

    #[test]
    fn an_image_that_wasnt_made_is_known() {
        let good = ["==> Initcpio image generation successful"];
        assert_eq!(images(&good).images, []);
        let failed = |file: &str| {
            [Image {
                file: file.into(),
                at: FIRST + 1,
            }]
        };
        let fallback = failed("/boot/initramfs-linux-fallback.img");
        // It ended somewhere, or says so itself.
        assert_eq!(images(&[]).images, fallback);
        assert_eq!(
            images(&["  -> Early uncompressed CPIO image generation successful"]).images,
            fallback
        );
        let errors = [
            "==> ERROR: module not found: 'nvidia'",
            "==> WARNING: errors were encountered during the build. The image may not be complete.",
        ];
        assert_eq!(images(&errors).images, fallback);
        // One with the kernel in it fails after the first part went well.
        let one = [good[0], "==> ERROR: Unified kernel image generation FAILED"];
        assert_eq!(images(&one).images, fallback);
        let both = [good[0], "==> Unified kernel image generation successful"];
        assert_eq!(images(&both).images, []);
        // The next try went well.
        let mut again = errors.to_vec();
        again.extend([
            "==> Building image from preset: /etc/mkinitcpio.d/linux.preset: 'fallback'",
            "  -> -k /boot/vmlinuz-linux -g /boot/initramfs-linux-fallback.img -S autodetect",
            "==> Starting build: '6.2-1'",
            good[0],
        ]);
        assert_eq!(images(&again).images, []);
    }
}
