//! What the daemon asks of `skyarch-flatpak`, the program that speaks to Flatpak's library, and
//! what it answers: one job a process, a line of JSON each way.
//!
//! The job is the first line of its input. It goes on while the input is open: closing it is how
//! a job is stopped, so one never outlives the daemon.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::elsewhere::Elsewhere;
use crate::metadata::Metadata;

/// A job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "job", rename_all = "snake_case")]
pub enum Job {
    /// Takes Flathub away again where an install was killed that had added it. Every other job does
    /// that first.
    Tidy,
    /// Fetches Flathub's catalogue, if there is a newer one.
    Refresh,
    /// Finds out what installing an app comes to; nothing is changed.
    Plan {
        /// The app's ID.
        id: String,
        /// Its branch.
        branch: String,
    },
    /// Installs an app for this user, if that still comes to what the plan says.
    Install {
        /// What the person approved.
        plan: Plan,
    },
    /// Finds out what removing one of this user's apps comes to; nothing is changed.
    Look {
        /// The app's ID.
        id: String,
        /// Whether its data is to go too: then it has to be known who else uses that.
        data: bool,
    },
    /// Removes one of this user's apps.
    Remove {
        /// What the person approved.
        installed: Installed,
        /// Whether its data goes too.
        data: bool,
    },
    /// Finds out what there is that is newer of what this user has from Flathub; nothing is changed.
    Updates,
    /// Updates this user's apps from Flathub, if that still comes to what was found out.
    Update {
        /// What the person was shown.
        updates: Updates,
    },
}

/// What a job tells while it runs, and at its end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// How far it is.
    Progress(Progress),
    /// Its end: it is done.
    Done(Done),
    /// Its end: it isn't.
    Failed(Failed),
}

/// How far a job is.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Progress {
    /// Of a hundred.
    pub percent: u8,
}

/// How often a job says that it gets on while its percent stays the same.
const GETS_ON: Duration = Duration::from_secs(30);

/// When a job tells how far it is: with each percent, and in between now and then as long as something
/// comes in. On a slow line one percent of a large app takes many minutes.
#[derive(Debug)]
pub struct Telling {
    percent: u8,
    bytes: u64,
    at: Instant,
}

impl Telling {
    /// From `now` on, with nothing told yet.
    pub fn new(now: Instant) -> Telling {
        Telling {
            percent: 0,
            bytes: 0,
            at: now,
        }
    }

    /// What to tell when it is at `percent`, and has fetched `bytes` of what it fetches now.
    pub fn tells(&mut self, percent: u8, bytes: u64, now: Instant) -> Option<Progress> {
        let gets_on = bytes != self.bytes && now.duration_since(self.at) >= GETS_ON;
        if percent <= self.percent && !gets_on {
            return None;
        }
        let percent = percent.max(self.percent);
        *self = Telling {
            percent,
            bytes,
            at: now,
        };
        Some(Progress { percent })
    }
}

/// What a job that is done gives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "done", rename_all = "snake_case")]
pub enum Done {
    /// It was all there was to do.
    Nothing,
    Plan(Plan),
    Look(Installed),
    Updates(Updates),
}

/// Why a job isn't done.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failed {
    /// In words.
    pub why: String,
    /// What was approved no longer fits: it may be asked about anew.
    #[serde(default)]
    pub changed: bool,
}

impl Failed {
    pub fn new(why: impl Into<String>) -> Failed {
        Failed {
            why: why.into(),
            changed: false,
        }
    }

    pub fn changed(why: impl Into<String>) -> Failed {
        Failed {
            why: why.into(),
            changed: true,
        }
    }
}

/// What installing an app comes to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub id: String,
    pub branch: String,
    /// The version of the app: its commit, which is signed.
    pub commit: String,
    /// Its metadata, from that commit: what it may reach.
    pub metadata: Metadata,
    /// What is fetched for all of it, in bytes, and what that takes on the disk.
    pub download: u64,
    pub installed: u64,
    /// What comes with it: runtimes and its extensions, as Flatpak names them.
    pub with: Vec<String>,
    /// What isn't Flathub's, and comes from other servers.
    pub elsewhere: Vec<Elsewhere>,
    /// What goes, as nothing uses it any more once the rest is up to date.
    pub drops: Vec<String>,
    /// Whether Flathub has to be set up for this user first.
    pub adds_flathub: bool,
}

/// How much more a plan may fetch than what was approved: a runtime gets small updates all the time.
const MORE: u64 = 20_000_000;

impl Plan {
    /// Why what was approved doesn't cover `now`, if it doesn't.
    pub fn differs(&self, now: &Plan) -> Option<String> {
        if (&self.id, &self.branch) != (&now.id, &now.branch) {
            return Some("it is another app now".into());
        }
        if self.metadata != now.metadata {
            return Some("what the app may reach has changed".into());
        }
        if self.commit != now.commit {
            return Some("there is another version of the app now".into());
        }
        if now.adds_flathub && !self.adds_flathub {
            return Some("Flathub isn't set up any more".into());
        }
        if let Some(new) = now.with.iter().find(|w| !self.with.contains(w)) {
            return Some(format!("{new} would come with it now"));
        }
        let known = |from: &&Elsewhere| self.elsewhere.contains(from);
        if let Some(new) = now.elsewhere.iter().find(|from| !known(from)) {
            return Some(format!("{} would come from elsewhere now", new.part));
        }
        if let Some(old) = now.drops.iter().find(|d| !self.drops.contains(d)) {
            return Some(format!("{old} would be removed now"));
        }
        if now.download > self.download + self.download / 10 + MORE {
            return Some("it is a much larger download now".into());
        }
        None
    }
}

/// What is newer on Flathub, of what this user has.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Updates {
    pub apps: Vec<Newer>,
    /// What else is fetched: runtimes, translations and the like, as Flatpak names them.
    pub with: Vec<String>,
    /// What is fetched for all of it, in bytes.
    pub download: u64,
}

/// An app that there is a newer version of.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Newer {
    /// What Flatpak calls it: `app/org.gimp.GIMP/x86_64/stable`.
    pub reference: String,
    pub name: String,
    /// The version that is installed: its commit.
    pub from: String,
    /// What it may reach that the installed version may not, in words.
    pub reaches: Vec<String>,
}

impl Updates {
    pub fn is_empty(&self) -> bool {
        self.apps.is_empty() && self.with.is_empty()
    }

    /// Why what the person was shown doesn't cover `now`, if it doesn't. A still newer version, or less, is
    /// covered: only what an app may reach is theirs to know first.
    pub fn differs(&self, now: &Updates) -> Option<String> {
        now.apps.iter().find_map(|app| {
            let shown = self.apps.iter().find(|a| a.reference == app.reference);
            let shown = shown.map_or(&[][..], |a| &a.reaches);
            let more = app.reaches.iter().find(|what| !shown.contains(what))?;
            Some(format!("the new version of {} may reach {more}", app.name))
        })
    }
}

/// What an app keeps in the person's home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Data {
    Nothing,
    /// A folder of this many bytes.
    Folder(u64),
    /// Its folder is a link to another place, which stays.
    Linked,
}

/// An app of this user's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Installed {
    pub id: String,
    pub arch: String,
    pub branch: String,
    pub commit: String,
    /// What it takes on the disk, in bytes.
    pub size: u64,
    pub data: Data,
    /// Where it came from, as Flatpak calls it.
    pub origin: String,
    /// What goes with it besides its own parts: runtimes that get no updates any more, and that
    /// nothing else uses.
    pub with: Vec<String>,
    /// Where else it is installed, in words: `for everybody on this computer`. They all share its
    /// data.
    pub shared: Vec<String>,
}

impl Installed {
    /// Why what was approved doesn't cover `now`, if it doesn't. `data` is whether that goes too.
    pub fn differs(&self, now: &Installed, data: bool) -> Option<String> {
        if (self.reference(), &self.commit) != (now.reference(), &now.commit) {
            return Some("another version of it is installed now".into());
        }
        let as_said = matches!(
            (self.data, now.data),
            (Data::Folder(_), Data::Folder(_)) | (_, Data::Nothing)
        );
        if data && !as_said {
            return Some("its data isn't where it was".into());
        }
        if let Some(new) = now.with.iter().find(|w| !self.with.contains(w)) {
            return Some(format!("{new} would go with it now"));
        }
        if let Some(new) = now.shared.iter().find(|s| data && !self.shared.contains(s)) {
            return Some(format!(
                "it is also installed {new} now, with the same data"
            ));
        }
        None
    }

    /// Whether `reference` is one of its own parts, such as its translations.
    pub fn is_part(&self, reference: &str) -> bool {
        reference
            .strip_prefix("runtime/")
            .and_then(|r| r.strip_prefix(&self.id))
            .is_some_and(|r| r.starts_with('.'))
    }

    /// Whether removing it may take `reference` along.
    pub fn takes(&self, reference: &str) -> bool {
        reference == self.reference()
            || self.is_part(reference)
            || self.with.iter().any(|w| w == reference)
    }

    /// What Flatpak calls it: `app/org.gimp.GIMP/x86_64/stable`.
    pub fn reference(&self) -> String {
        reference(&self.id, &self.arch, &self.branch)
    }
}

/// What Flatpak calls the app `id` of `arch` and `branch`.
pub fn reference(id: &str, arch: &str, branch: &str) -> String {
    format!("app/{id}/{arch}/{branch}")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn plan() -> Plan {
        Plan {
            id: "org.gimp.GIMP".into(),
            branch: "stable".into(),
            commit: "abc".into(),
            metadata: Metadata::of(&[("Context", "shared", "network;")]),
            download: 126_000_000,
            installed: 400_000_000,
            with: vec!["runtime/org.gnome.Platform/x86_64/51".into()],
            elsewhere: Vec::new(),
            drops: Vec::new(),
            adds_flathub: true,
        }
    }

    #[test]
    fn a_plan_covers_itself_and_less() {
        let approved = plan();
        assert_eq!(approved.differs(&approved), None);
        // The runtime was installed meanwhile, and Flathub set up.
        let less = Plan {
            with: Vec::new(),
            download: 20_000_000,
            adds_flathub: false,
            ..plan()
        };
        assert_eq!(approved.differs(&less), None);
    }

    #[test]
    fn what_an_update_may_reach_is_shown_first() {
        let app = |id: &str, reaches: &[&str]| Newer {
            reference: format!("app/{id}/x86_64/stable"),
            name: id.into(),
            reaches: reaches.iter().map(|r| (*r).into()).collect(),
            ..Newer::default()
        };
        let of = |apps: Vec<Newer>| Updates {
            apps,
            ..Updates::default()
        };
        let shown = of(vec![app("Maps", &["your location"]), app("Notes", &[])]);
        // Less, and one more app that reaches nothing new.
        let now = of(vec![app("Maps", &[]), app("Chess", &[])]);
        assert_eq!(shown.differs(&now), None);
        assert_eq!(shown.differs(&shown), None);
        for more in [
            app("Notes", &["the network"]),
            app("Chess", &["the network"]),
        ] {
            let why = shown.differs(&of(vec![more])).unwrap();
            assert!(why.ends_with("may reach the network"), "{why}");
        }
    }

    #[test]
    fn a_plan_covers_nothing_else() {
        let approved = plan();
        for now in [
            Plan {
                id: "org.example.Other".into(),
                ..plan()
            },
            Plan {
                commit: "def".into(),
                ..plan()
            },
            Plan {
                metadata: Metadata::of(&[("Context", "filesystems", "home;")]),
                ..plan()
            },
            Plan {
                with: vec!["runtime/org.example.More/x86_64/1".into()],
                ..plan()
            },
            Plan {
                elsewhere: vec![Elsewhere {
                    part: "app/org.gimp.GIMP/x86_64/stable".into(),
                    hosts: vec!["example.org".into()],
                    size: 1,
                }],
                ..plan()
            },
            Plan {
                drops: vec!["runtime/org.gnome.Platform/x86_64/44".into()],
                ..plan()
            },
            Plan {
                download: 900_000_000,
                ..plan()
            },
        ] {
            assert!(approved.differs(&now).is_some(), "{now:?}");
        }
        let set_up = Plan {
            adds_flathub: false,
            ..plan()
        };
        assert!(set_up.differs(&plan()).is_some());
    }

    #[test]
    fn a_removal_covers_its_own_parts_and_what_was_named() {
        let old = "runtime/org.gnome.Platform/x86_64/44";
        let approved = Installed {
            id: "org.gimp.GIMP".into(),
            arch: "x86_64".into(),
            branch: "stable".into(),
            commit: "abc".into(),
            size: 1,
            data: Data::Folder(1),
            origin: "flathub".into(),
            with: vec![old.into()],
            shared: Vec::new(),
        };
        for goes in [
            "app/org.gimp.GIMP/x86_64/stable",
            "runtime/org.gimp.GIMP.Locale/x86_64/stable",
            old,
        ] {
            assert!(approved.takes(goes), "{goes}");
        }
        for stays in [
            "app/org.gimp.GIMP/x86_64/beta",
            "app/org.gimp.GIMP.Other/x86_64/stable",
            "runtime/org.gimp.GIMPLocale/x86_64/stable",
            "runtime/org.gnome.Platform/x86_64/51",
        ] {
            assert!(!approved.takes(stays), "{stays}");
        }
        assert_eq!(approved.differs(&approved, true), None);
        let mut now = approved.clone();
        now.with.clear();
        now.shared = vec!["for everybody".into()];
        assert_eq!(approved.differs(&now, false), None);
        assert!(approved.differs(&now, true).is_some());
        now = Installed {
            data: Data::Linked,
            ..approved.clone()
        };
        assert_eq!(approved.differs(&now, false), None);
        assert!(approved.differs(&now, true).is_some());
        now.data = Data::Folder(900);
        assert_eq!(approved.differs(&now, true), None);
        now.data = Data::Nothing;
        assert_eq!(approved.differs(&now, true), None);
        now = Installed {
            with: vec![old.into(), "runtime/org.example.More/x86_64/1".into()],
            ..approved.clone()
        };
        assert!(approved.differs(&now, false).is_some());
    }

    #[test]
    fn a_slow_job_says_that_it_gets_on() {
        let begun = Instant::now();
        let at = |seconds| begun + Duration::from_secs(seconds);
        let mut telling = Telling::new(begun);
        let mut tells = |percent, bytes, seconds| {
            let told = telling.tells(percent, bytes, at(seconds));
            told.map(|progress| progress.percent)
        };
        assert_eq!(tells(0, 5, 1), None);
        assert_eq!(tells(1, 10, 2), Some(1));
        assert_eq!(tells(1, 20, 31), None);
        assert_eq!(tells(1, 30, 32), Some(1));
        assert_eq!(tells(1, 40, 61), None);
        // The next part begins with nothing, and never takes the percent back.
        assert_eq!(tells(0, 2, 62), Some(1));
        // Nothing came in.
        assert_eq!(tells(1, 2, 500), None);
        assert_eq!(tells(2, 2, 501), Some(2));
    }

    #[test]
    fn jobs_and_events_are_a_line_each() {
        for job in [
            Job::Refresh,
            Job::Updates,
            Job::Install { plan: plan() },
            Job::Look {
                id: "org.gimp.GIMP".into(),
                data: true,
            },
        ] {
            let line = serde_json::to_string(&job).unwrap();
            assert!(!line.contains('\n'));
            assert_eq!(serde_json::from_str::<Job>(&line).unwrap(), job);
        }
        for event in [
            Event::Progress(Progress { percent: 4 }),
            Event::Done(Done::Nothing),
            Event::Done(Done::Plan(plan())),
            Event::Failed(Failed::changed("x")),
        ] {
            let line = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), event);
        }
    }
}
