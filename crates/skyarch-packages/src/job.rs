//! What the service asks of its worker, and what that answers: one job a process, JSON by the line.
//!
//! The job is the first line of the worker's input. Closing that input is how a job is given up,
//! which it is until it begins to change the system, or pacman's lists for it. From [`Event::Lists`] or
//! [`Event::Changing`] on it goes on to its end, whatever becomes of the service. [`Event::Lists`] is such a point too, a little earlier.

use serde::{Deserialize, Serialize};

use crate::plan::Plan;

/// A job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "job", rename_all = "snake_case")]
pub enum Job {
    /// Fetches the repositories' lists, and finds out what an upgrade with these packages comes to.
    /// Nothing of the system is changed.
    Plan {
        /// Checked by [`crate::plan::names`]; none for an upgrade alone.
        names: Vec<String>,
    },
    /// Finds out what removing these packages comes to. Nothing is fetched or changed.
    PlanRemoval { names: Vec<String> },
    /// Does what the plan says, if it still comes to that.
    Apply {
        plan: Plan,
        /// The user who wants it, for pacman's log.
        by: u32,
    },
}

/// What a job tells while it runs, and at its end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// How far it is.
    Progress(Progress),
    /// pacman's lock file is the job's now, or no more with `None`.
    Lock { file: Option<String> },
    /// All is fetched and checked, and pacman gets the newer lists now: the job can't be given up any
    /// more, as with those the system has to be upgraded.
    Lists,
    /// From now on the system is changed: the job can't be given up any more.
    Changing,
    /// This package is installed, upgraded or removed.
    Package { name: String },
    /// The job breaks off at this package, though it may have been told as dealt with: not all of its
    /// files are in place, and libalpm has its new version on record all the same.
    Unfinished { name: String },
    /// Why it breaks off, where more is known than libalpm's last word: a line of libalpm's, or the
    /// last that the package's script printed.
    Reason { line: String },
    /// Its end: it is done.
    Done(Done),
    /// Its end: it isn't.
    Failed(Failed),
}

/// What a job is at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Fetching the repositories' lists.
    Lists,
    /// Finding out what belongs to it.
    Resolving,
    /// Fetching the packages.
    Fetching,
    /// Checking their signatures and files.
    Checking,
    /// Installing, upgrading and removing.
    Changing,
    /// What the packages have run after it.
    Finishing,
}

/// How far a job is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub stage: Stage,
    /// Of a hundred, of this stage.
    pub percent: u8,
}

/// What a job that is done gives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "done", rename_all = "snake_case")]
pub enum Done {
    Plan(Plan),
    Applied(Applied),
}

/// What came of a plan that was carried out.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Applied {
    /// Settings of new versions that are beside the person's own (`….pacnew`), for them to look at.
    pub pacnew: Vec<String>,
    /// Settings the person had changed, of packages that are gone, kept beside (`….pacsave`).
    #[serde(default)]
    pub pacsave: Vec<String>,
    /// What libalpm complained of on the way, in its words, and what is harmless so far.
    pub warnings: Vec<String>,
    /// What failed though the packages are changed: hooks and scripts that run with them.
    #[serde(default)]
    pub troubles: Vec<Trouble>,
    /// Packages whose new version is only used after a restart.
    pub restart: Vec<String>,
}

/// Something that failed beside the packages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trouble {
    #[serde(flatten)]
    pub what: What,
    /// The last lines it printed, and what libalpm said before its last word.
    pub said: Vec<String>,
    /// libalpm's last word on it, where it said something: that it failed, mostly.
    #[serde(default)]
    pub word: Option<String>,
}

/// What runs with the packages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "snake_case")]
pub enum What {
    /// A hook, by its file's name and what it says it does.
    Hook { name: String, about: String },
    /// A script of this package, or putting its files in place.
    Package { name: String },
    /// Something that libalpm does for all of them.
    Library,
}

/// Why a job isn't done.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failed {
    /// In words.
    pub why: String,
    /// What was approved no longer fits: it may be asked about anew.
    #[serde(default)]
    pub changed: bool,
    /// What is left of it, when it broke off after it had begun to change the system.
    #[serde(default)]
    pub broke_off: Option<Box<BrokeOff>>,
    /// pacman's lock file, where the job left it: as long as it is there, no packages can be changed.
    #[serde(default)]
    pub lock: Option<String>,
    /// pacman has newer lists of packages than those the system was upgraded from.
    #[serde(default)]
    pub newer_lists: bool,
}

/// How far a job got that broke off.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BrokeOff {
    /// The packages that were dealt with, and those that weren't.
    pub done: Vec<String>,
    pub not_done: Vec<String>,
    /// Of those that weren't, the one it broke off at, where that was being installed: an upgrade
    /// alone may take it for up to date.
    #[serde(default)]
    pub again: Option<String>,
    /// Why, in a line of libalpm's or of a package's script: text from outside.
    #[serde(default)]
    pub reason: Option<String>,
}

/// How sure it is that a disk is full.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Full {
    Probably,
    Surely,
}

/// Whether libalpm says there that a disk is full: as the system says it, or by its own reckoning. When a
/// file of a package can't be written, libalpm has only the words of what unpacks it, which are the
/// same for any reason; a full disk is the likely one. The worker speaks no other language.
pub fn tells_full(text: &str) -> Option<Full> {
    let says = |words: &str| text.contains(words);
    if says("No space left on device") || says("not enough free disk space") {
        Some(Full::Surely)
    } else {
        says("(Write failed)").then_some(Full::Probably)
    }
}

impl Failed {
    pub fn new(why: impl Into<String>) -> Failed {
        Failed {
            why: why.into(),
            changed: false,
            broke_off: None,
            lock: None,
            newer_lists: false,
        }
    }

    pub fn changed(why: impl Into<String>) -> Failed {
        Failed {
            changed: true,
            ..Failed::new(why)
        }
    }
}

impl From<String> for Failed {
    fn from(why: String) -> Failed {
        Failed::new(why)
    }
}
