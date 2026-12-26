//! What went wrong beside the packages: the hooks and scripts that run with them.
//!
//! libalpm goes on when one of them fails, and the job is done all the same: what comes after the
//! packages, such as the kernel's start image, isn't looked at by it. It only logs an error, without
//! saying whose. So whoever hears its events says here what is running, what that prints and which
//! errors come, and gets what failed, with the last lines it printed.

use std::collections::VecDeque;

use crate::job::{Trouble, What, tells_full};

/// How many of the last lines of what failed are kept.
const LINES: usize = 12;
/// How many troubles are kept; all are in pacman's log.
const MOST: usize = 20;

/// Listens for troubles, from the first hook to the last.
#[derive(Debug, Default)]
pub struct Troubles {
    running: Option<Running>,
    /// What ran last, also when it is at its end.
    last: Option<What>,
    found: Vec<Trouble>,
}

#[derive(Debug)]
struct Running {
    what: What,
    said: VecDeque<String>,
    /// libalpm's last word on it.
    word: Option<String>,
    failed: bool,
}

impl Running {
    /// Keeps the line, and of more than [`LINES`] the last: a full disk gives an error for each file.
    /// The one that says that it is full stays.
    fn keep(&mut self, line: String) {
        if self.said.len() >= LINES {
            let full = |line: &String| tells_full(line).is_some();
            let only = self.said.iter().filter(|line| full(line)).count() == 1;
            let first = usize::from(only && self.said.front().is_some_and(full));
            self.said.remove(first);
        }
        self.said.push_back(line);
    }
}

impl Troubles {
    /// This runs from now on, and what ran before doesn't any more.
    pub fn begin(&mut self, what: What) {
        self.end();
        self.last = Some(what.clone());
        self.running = Some(Running {
            what,
            said: VecDeque::new(),
            word: None,
            failed: false,
        });
    }

    /// What runs printed this.
    pub fn printed(&mut self, text: &str) {
        let Some(running) = &mut self.running else {
            return;
        };
        for line in text.lines().map(str::trim_end) {
            if line.is_empty() {
                continue;
            }
            running.failed |= tells_failure(line);
            running.keep(line.to_owned());
        }
    }

    /// libalpm logged this error.
    pub fn error(&mut self, text: &str) {
        match &mut self.running {
            Some(running) => {
                running.failed = true;
                if let Some(before) = running.word.replace(text.to_owned()) {
                    running.keep(before);
                }
            }
            None => self.add(Trouble {
                what: What::Library,
                said: Vec::new(),
                word: Some(text.to_owned()),
            }),
        }
    }

    /// What ran is at its end.
    pub fn end(&mut self) {
        if let Some(running) = self.running.take().filter(|r| r.failed) {
            self.add(Trouble {
                what: running.what,
                said: running.said.into(),
                word: running.word,
            });
        }
    }

    /// Where the job broke off, if that is known: at a hook that may end it all before it begins, or at
    /// a package. libalpm goes no further than the package it can't put in place, but tells it as
    /// done like the others, once its error is logged. It begins anew.
    pub fn broke_at(&mut self) -> Option<Trouble> {
        let last = self.last.take();
        // One that never came to its end, though nothing was logged.
        if let Some(running) = &mut self.running {
            running.failed |= matches!(running.what, What::Package { .. });
        }
        let mut found = self.take();
        match last {
            Some(what @ What::Package { .. }) => found.into_iter().rfind(|t| t.what == what),
            // The other hooks run all the same, whichever fails.
            _ => found.pop().filter(|t| matches!(t.what, What::Hook { .. })),
        }
    }

    /// All that failed. It begins anew.
    pub fn take(&mut self) -> Vec<Trouble> {
        self.end();
        std::mem::take(&mut self.found)
    }

    fn add(&mut self, trouble: Trouble) {
        if let Some(last) = self.found.last_mut()
            && last.what == trouble.what
            && last.said.len() < LINES
        {
            last.said.extend(last.word.take());
            last.said.extend(trouble.said);
            last.word = trouble.word;
            return;
        }
        if self.found.len() >= MOST {
            // The hooks for the computer's start come late, and matter most.
            let small = self.found.iter().position(|t| !t.may_not_start(&[]));
            self.found.remove(small.unwrap_or(0));
        }
        self.found.push(trouble);
    }
}

/// Whether a line says that something failed that the program itself doesn't end with an error for:
/// mkinitcpio's and makepkg's way to say it, dkms's own, and that of Arch's hook for dkms, which only
/// warns when a kernel module can't be built.
fn tells_failure(line: &str) -> bool {
    line.starts_with("==> ERROR:")
        || line.starts_with("Error! ")
        || (line.starts_with("==> WARNING: `") && line.contains("' exited "))
}

impl Trouble {
    /// Why it failed, where that is told before the last word: that a disk is full, or else the line
    /// before it.
    pub fn reason(&self) -> Option<&str> {
        let full = self.said.iter().find(|line| tells_full(line).is_some());
        full.or(self.said.last()).map(String::as_str)
    }

    /// Whether the computer may not start as it is: what makes the kernel's start image, its modules
    /// or the boot menu failed, or something of a package that is needed for it, of which `vital`
    /// were upgraded.
    pub fn may_not_start(&self, vital: &[String]) -> bool {
        const BOOT: [&str; 15] = [
            "mkinitcpio",
            "initcpio",
            "initramfs",
            "dracut",
            "booster",
            "dkms",
            "depmod",
            "kernel",
            "grub",
            "systemd-boot",
            "bootctl",
            "limine",
            "refind",
            "sbctl",
            "ukify",
        ];
        match &self.what {
            What::Hook { name, about } => {
                let called = format!("{name} {about}").to_lowercase();
                BOOT.iter().any(|boot| called.contains(boot))
            }
            What::Package { name } => vital.contains(name),
            What::Library => !vital.is_empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::Full;

    fn hook(name: &str) -> What {
        What::Hook {
            name: name.into(),
            about: String::new(),
        }
    }

    fn package(name: &str) -> What {
        What::Package { name: name.into() }
    }

    const FAILED: &str = "command failed to execute correctly";

    #[test]
    fn a_failed_hook_is_kept_with_what_it_printed() {
        let mut troubles = Troubles::default();
        troubles.begin(package("linux"));
        troubles.printed("fine\n");
        troubles.begin(hook("30-update-mime-database.hook"));
        troubles.printed("a harmless warning\n");
        troubles.end();
        troubles.begin(hook("90-mkinitcpio-install.hook"));
        for n in 0..LINES {
            troubles.printed(&format!("  -> {n}\n"));
        }
        troubles.printed("cp: No space left on device\n\n");
        troubles.error(FAILED);
        troubles.begin(hook("gtk-update-icon-cache.hook"));
        troubles.printed("fine\n");
        let found = troubles.take();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].what, hook("90-mkinitcpio-install.hook"));
        let said = &found[0].said;
        assert_eq!(said.len(), LINES);
        assert_eq!(said.last().unwrap(), "cp: No space left on device");
        assert_eq!(found[0].word.as_deref(), Some(FAILED));
        assert!(troubles.take().is_empty());
        // Of very many the one that matters is there.
        troubles.begin(hook("90-mkinitcpio-install.hook"));
        troubles.error(FAILED);
        for n in 0..2 * MOST {
            troubles.begin(package(&format!("p{n}")));
            troubles.error(FAILED);
        }
        let found = troubles.take();
        assert_eq!(found.len(), MOST);
        assert!(found[0].may_not_start(&[]));
    }

    #[test]
    fn a_package_s_script_and_what_runs_in_nobody_s_name_count_too() {
        let mut troubles = Troubles::default();
        troubles.begin(package("krita"));
        troubles.printed("chown: invalid user");
        troubles.error(FAILED);
        troubles.end();
        // As ldconfig runs, after all packages and before the hooks.
        troubles.printed("nobody's");
        troubles.error(FAILED);
        let found = troubles.take();
        let what: Vec<&What> = found.iter().map(|t| &t.what).collect();
        assert_eq!(what, [&package("krita"), &What::Library]);
        assert!(found[1].said.is_empty());
        assert_eq!(found[1].word.as_deref(), Some(FAILED));
    }

    #[test]
    fn libalpm_s_last_word_is_kept_apart_from_what_was_said() {
        let mut troubles = Troubles::default();
        // What failed is told by the word before the last.
        troubles.begin(package("krita"));
        troubles.error("could not extract usr/bin/krita (Write failed)");
        troubles.error("problem occurred while installing krita");
        // One that ends without an error has no such word: all lines are its own.
        troubles.begin(hook("70-dkms-install.hook"));
        troubles.printed("==> WARNING: `dkms install nvidia/575 -k 6.17' exited 10");
        let found = troubles.take();
        assert_eq!(
            found[0].said,
            ["could not extract usr/bin/krita (Write failed)"]
        );
        let word = Some("problem occurred while installing krita");
        assert_eq!(found[0].word.as_deref(), word);
        assert_eq!(found[1].said.len(), 1);
        assert_eq!(found[1].word, None);
        // Two of nobody's are one trouble, and only the last word is the last.
        troubles.error("one");
        troubles.error("two");
        let found = troubles.take();
        assert_eq!((found.len(), found[0].said.len()), (1, 1));
        assert_eq!(found[0].word.as_deref(), Some("two"));
    }

    #[test]
    fn a_job_breaks_off_at_the_package_that_couldn_t_be_put_in_place() {
        let mut troubles = Troubles::default();
        // Its script failed, and the job went on.
        troubles.begin(package("libdvbpsi"));
        troubles.error(FAILED);
        troubles.end();
        troubles.begin(package("vlc"));
        troubles.error("problem occurred while upgrading vlc");
        troubles.end();
        let broke_at = |troubles: &mut Troubles| troubles.broke_at().map(|t| t.what);
        assert_eq!(broke_at(&mut troubles), Some(package("vlc")));
        assert_eq!(broke_at(&mut troubles), None);
        // It never got to its end, and nothing was logged.
        troubles.begin(package("vlc"));
        assert_eq!(broke_at(&mut troubles), Some(package("vlc")));
        // An earlier one's trouble says nothing of where it broke off.
        troubles.begin(package("libdvbpsi"));
        troubles.error(FAILED);
        troubles.begin(package("vlc"));
        troubles.end();
        assert_eq!(broke_at(&mut troubles), None);
        // A hook ends it before it begins, and the rest of the hooks run nevertheless.
        troubles.begin(hook("10-snapshot.hook"));
        troubles.error(FAILED);
        troubles.begin(hook("20-other.hook"));
        troubles.end();
        assert_eq!(broke_at(&mut troubles), Some(hook("10-snapshot.hook")));
    }

    #[test]
    fn a_full_disk_is_told_as_the_reason_among_many_errors() {
        let mut troubles = Troubles::default();
        troubles.begin(package("krita"));
        let full = "could not extract usr/bin/krita (Write failed)";
        troubles.error(full);
        for n in 0..3 * LINES {
            troubles.error(&format!(
                "could not extract usr/share/krita/{n} (Can't create)"
            ));
        }
        troubles.error("problem occurred while installing krita");
        troubles.end();
        let broke = troubles.broke_at().unwrap();
        assert_eq!(broke.said.len(), LINES);
        assert_eq!(broke.reason(), Some(full));
        assert_eq!(tells_full(full), Some(Full::Probably));
        let cp = "cp: error writing '/boot/x': No space left on device";
        assert_eq!(tells_full(cp), Some(Full::Surely));
        // Another reason is the last that was told before the word that it failed.
        troubles.begin(package("krita"));
        troubles.error("one");
        troubles.error("two");
        troubles.error("problem occurred while installing krita");
        assert_eq!(troubles.broke_at().unwrap().reason(), Some("two"));
    }

    #[test]
    fn some_say_that_they_failed_and_end_well() {
        let failed = |line: &str| {
            let mut troubles = Troubles::default();
            troubles.begin(hook("70-dkms-install.hook"));
            troubles.printed(line);
            !troubles.take().is_empty()
        };
        assert!(failed("==> ERROR: module not found: `nvidia'"));
        assert!(failed(
            "==> WARNING: `dkms install --no-depmod nvidia/575 -k 6.17' exited 10"
        ));
        assert!(failed(
            "Error! Bad return status for module build on kernel: 6.17"
        ));
        assert!(!failed(
            "==> WARNING: Possibly missing firmware for module: `ast'"
        ));
        assert!(!failed("installing the errors' texts"));
    }

    #[test]
    fn what_the_computer_needs_to_start_is_known() {
        let none: &[String] = &[];
        let vital = &["linux".to_owned()][..];
        let trouble = |what| Trouble {
            what,
            said: Vec::new(),
            word: None,
        };
        for name in [
            "90-mkinitcpio-install.hook",
            "70-dkms-install.hook",
            "60-depmod.hook",
        ] {
            assert!(trouble(hook(name)).may_not_start(none), "{name}");
        }
        let about = What::Hook {
            name: "95-own.hook".into(),
            about: "Updating GRUB's menu...".into(),
        };
        assert!(trouble(about).may_not_start(none));
        assert!(!trouble(hook("update-desktop-database.hook")).may_not_start(vital));
        assert!(trouble(package("linux")).may_not_start(vital));
        assert!(!trouble(package("krita")).may_not_start(vital));
        assert!(trouble(What::Library).may_not_start(vital));
        assert!(!trouble(What::Library).may_not_start(none));
    }
}
