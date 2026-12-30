//! *Install skyarch*, the window of the live medium: its pages, what the person's answers have to
//! be, and the words about the disk. Whether an answer can be used is `skyarch-installd`'s to say
//! in the end; these checks are the same, so that it is said on the page it belongs to.

use serde::{Deserialize, Serialize};
use serde_json::json;
use skyarch_system::regions::Xkb;

use crate::flow::{Flow, Page};
use crate::install1::State;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InstallPage {
    Welcome,
    /// What to know before using skyarch, agreed to.
    Disclaimer,
    /// Language and keyboard.
    Locale,
    Network,
    Disk,
    User,
    Timezone,
    /// What will happen, and the disk's name typed.
    Review,
    Progress,
    Done,
}

impl Page for InstallPage {
    const ALL: &'static [InstallPage] = &[
        InstallPage::Welcome,
        InstallPage::Disclaimer,
        InstallPage::Locale,
        InstallPage::Network,
        InstallPage::Disk,
        InstallPage::User,
        InstallPage::Timezone,
        InstallPage::Review,
        InstallPage::Progress,
        InstallPage::Done,
    ];

    fn id(self) -> &'static str {
        match self {
            InstallPage::Welcome => "welcome",
            InstallPage::Disclaimer => "disclaimer",
            InstallPage::Locale => "locale",
            InstallPage::Network => "network",
            InstallPage::Disk => "disk",
            InstallPage::User => "user",
            InstallPage::Timezone => "timezone",
            InstallPage::Review => "review",
            InstallPage::Progress => "progress",
            InstallPage::Done => "done",
        }
    }

    fn title(self) -> &'static str {
        match self {
            InstallPage::Welcome => "Welcome",
            InstallPage::Disclaimer => "Please read",
            InstallPage::Locale => "Language",
            InstallPage::Network => "Network",
            InstallPage::Disk => "Disk",
            InstallPage::User => "You",
            InstallPage::Timezone => "Time zone",
            InstallPage::Review => "Review",
            InstallPage::Progress => "Installing",
            InstallPage::Done => "Done",
        }
    }
}

/// A disk, as `Disks` of `ai.skyarch.Install1` has it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Disk {
    pub name: String,
    pub id: String,
    pub model: String,
    /// In bytes.
    pub size: u64,
    pub removable: bool,
    pub usable: bool,
    /// Why it isn't usable.
    pub why: String,
    /// What is on the disk itself, when it is used whole, without partitions.
    pub fs: String,
    pub label: String,
    pub partitions: Vec<Partition>,
    /// The largest free stretch.
    pub free: Room,
    /// Stands for its partitions as they were read; sent back with the answers.
    pub layout: String,
}

/// Where on a disk skyarch goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    /// All of it, erased.
    Disk,
    /// The free space, next to what is there.
    Free,
    /// One partition, by its name, erased.
    Partition(String),
}

/// Whether skyarch can go into the free space or in place of a partition.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Room {
    /// In bytes.
    pub size: u64,
    pub usable: bool,
    /// Why not, and what to do.
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Partition {
    pub name: String,
    pub size: u64,
    pub fs: String,
    pub label: String,
    /// What it is for, as docs/onboarding.md lists it.
    pub what: String,
    /// Windows' start program is on it.
    pub starts_windows: bool,
    pub room: Room,
}

impl Partition {
    /// What it is, in words.
    pub fn title(&self) -> String {
        let or = |words: &str| match self.label.trim() {
            "" => words.to_owned(),
            label => label.to_owned(),
        };
        match self.what.as_str() {
            "windows" => "Windows".into(),
            "start" => "Start files".into(),
            "reserved" => "Space Windows keeps free".into(),
            "repair" => "Windows' repair files".into(),
            "swap" => "Linux's swap space".into(),
            "linux" if self.label.trim().is_empty() => "Linux".into(),
            "linux" => format!("Linux ({})", self.label.trim()),
            "empty" => or("An empty partition"),
            "unfinished" => "An unfinished skyarch".into(),
            "other" => or("Part of another system"),
            "locked" => or("Locked with BitLocker"),
            "set" => or("Part of an LVM or RAID set"),
            _ => or("Files"),
        }
    }

    /// `315 GB · nvme0n1p4 · NTFS`, or why it can't be used.
    pub fn detail(&self) -> String {
        let mut parts = vec![size(self.size), self.name.clone()];
        if self.room.usable {
            match kind(&self.fs) {
                Kind::Nothing => parts.push("no files found".into()),
                Kind::Encrypted => parts.push("encrypted".into()),
                Kind::Shared => {}
                Kind::Files(fs) => parts.push(fs.into()),
            }
        } else {
            parts.push(self.room.why.clone());
        }
        parts.join(" · ")
    }

    /// What is on it, which goes.
    pub fn holds(&self) -> String {
        match kind(&self.fs) {
            Kind::Nothing => "No files were found on it.".into(),
            Kind::Encrypted => "It is encrypted, so what is on it can't be told.".into(),
            Kind::Shared => "It is part of an LVM or RAID set, which loses it.".into(),
            Kind::Files("swap") => "It is Linux's swap space.".into(),
            Kind::Files(fs) => format!("It holds files ({fs})."),
        }
    }
}

impl Disk {
    /// The disk's maker and model, or what it is when it doesn't say.
    pub fn title(&self) -> &str {
        match self.model.trim() {
            "" if self.removable => "Removable disk",
            "" => "Disk",
            model => model,
        }
    }

    /// `2.0 TB · nvme0n1 · 3 partitions`, or why it can't be used.
    pub fn detail(&self) -> String {
        let mut parts = vec![size(self.size), self.name.clone()];
        if self.removable {
            parts.push("removable".into());
        }
        parts.push(if !self.why.is_empty() {
            self.why.clone()
        } else {
            match (self.partitions.len(), kind(&self.fs)) {
                (0, Kind::Nothing) => "empty".into(),
                (0, Kind::Encrypted) => "encrypted".into(),
                (0, Kind::Shared) => "part of an LVM or RAID set".into(),
                (0, Kind::Files(_)) => "in use".into(),
                (1, _) => "1 partition".into(),
                (n, _) => format!("{n} partitions"),
            }
        });
        parts.join(" · ")
    }

    /// Whether the person has a choice on it other than the whole disk.
    pub fn has_places(&self) -> bool {
        !self.partitions.is_empty()
    }

    /// The place to begin with: none where something could stay, since only the person knows.
    pub fn first_place(&self) -> Option<Place> {
        let is_choice = self.free.usable || self.partitions.iter().any(|part| part.room.usable);
        (!is_choice).then_some(Place::Disk)
    }

    pub fn can_have(&self, place: &Place) -> bool {
        self.usable
            && match place {
                Place::Disk => true,
                Place::Free => self.free.usable,
                Place::Partition(_) => self.partition(place).is_some_and(|part| part.room.usable),
            }
    }

    pub fn partition(&self, place: &Place) -> Option<&Partition> {
        match place {
            Place::Partition(name) => self.partitions.iter().find(|part| part.name == *name),
            _ => None,
        }
    }

    /// `Windows (1.3 TB), Photos (315 GB), 484 GB free`: what matters to people.
    pub fn contents(&self) -> String {
        let mut all: Vec<String> = (self.partitions.iter())
            .filter(|part| part.what != "reserved" && part.what != "unfinished")
            .map(|part| format!("{} ({})", part.title(), size(part.size)))
            .collect();
        // Less than that is what partitioning leaves over.
        if self.free.size > 100_000_000 {
            all.push(format!("{} free", size(self.free.size)));
        }
        all.join(", ")
    }

    /// Everything that stays when skyarch goes to `place`: `Windows, Photos and Start files`.
    pub fn stays(&self, place: &Place) -> String {
        let goes = self.partition(place);
        let mut names: Vec<String> = Vec::new();
        for part in &self.partitions {
            let name = part.title();
            let is_small = matches!(&*part.what, "reserved" | "unfinished");
            if goes != Some(part) && !is_small && !names.contains(&name) {
                names.push(name);
            }
        }
        match names.split_last() {
            None => String::new(),
            Some((last, [])) => last.clone(),
            Some((last, others)) => format!("{} and {last}", others.join(", ")),
        }
    }

    fn has_windows(&self) -> bool {
        (self.partitions.iter())
            .any(|part| part.starts_windows || matches!(&*part.what, "windows" | "locked"))
    }

    /// What is on it, which goes.
    pub fn holds(&self) -> String {
        let partition = |p: &Partition| {
            let mut about = Vec::new();
            match kind(&p.fs) {
                Kind::Nothing => {}
                Kind::Encrypted => about.push("encrypted".into()),
                Kind::Shared => about.push("LVM or RAID".into()),
                Kind::Files(fs) => about.push(fs.to_owned()),
            }
            about.push(size(p.size));
            let name = if p.label.is_empty() {
                &p.name
            } else {
                &p.label
            };
            format!("{name} ({})", about.join(", "))
        };
        let list: Vec<String> = self.partitions.iter().map(partition).collect();
        match list.len() {
            0 => match kind(&self.fs) {
                Kind::Nothing => "It is empty.".into(),
                Kind::Encrypted => {
                    "It is encrypted as a whole, so what is on it can't be told.".into()
                }
                Kind::Shared => "It is part of an LVM or RAID set, which loses it.".into(),
                Kind::Files(fs) if self.label.is_empty() => format!("It holds files ({fs})."),
                Kind::Files(fs) => format!("It holds files: {} ({fs}).", self.label),
            },
            1 => format!("It has one partition: {}.", list[0]),
            n => format!("It has {n} partitions: {}.", list.join(", ")),
        }
    }
}

/// What a disk or partition is used for.
enum Kind<'a> {
    Nothing,
    Encrypted,
    /// With other disks, perhaps.
    Shared,
    /// A file system, as people know it.
    Files(&'a str),
}

/// From the name udev has for it (`ID_FS_TYPE`).
fn kind(fs: &str) -> Kind<'_> {
    match fs {
        "" => Kind::Nothing,
        "crypto_LUKS" | "BitLocker" => Kind::Encrypted,
        "LVM2_member" | "linux_raid_member" | "ddf_raid_member" | "isw_raid_member" => Kind::Shared,
        "vfat" => Kind::Files("FAT"),
        "exfat" => Kind::Files("exFAT"),
        "ntfs" => Kind::Files("NTFS"),
        "apfs" => Kind::Files("APFS"),
        "hfsplus" => Kind::Files("HFS+"),
        "iso9660" => Kind::Files("disc image"),
        "zfs_member" => Kind::Files("ZFS"),
        fs => Kind::Files(fs),
    }
}

/// The partition to start from, as `skyarch-installd` makes it.
const START: u64 = 1 << 30;

/// What is made at a place of this size, in a sentence.
pub fn made(room: u64, encrypted: bool) -> String {
    format!(
        "Two partitions are made there: one to start from ({}), and one for skyarch and your files ({}{}).",
        size(START),
        size(room.saturating_sub(START)),
        if encrypted { ", encrypted" } else { "" }
    )
}

/// The disk to suggest: the only one that can be used. Which of several is the person's to say,
/// and a removable one is never suggested.
pub fn suggested(disks: &[Disk]) -> Option<&Disk> {
    let mut usable = disks.iter().filter(|disk| disk.usable);
    let only = usable.next()?;
    (usable.next().is_none() && !only.removable).then_some(only)
}

/// A size in powers of 1000, as disks are sold.
pub fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = 0;
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    // As shown: 999.95 GB would read 1000.0.
    while value >= 999.5 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if value < 10.0 && unit > 0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// The person's answers but for the passwords, which are only in their fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answers {
    pub locale: String,
    pub keyboard: Option<Xkb>,
    pub disk: Option<Disk>,
    /// Where on the disk.
    pub place: Option<Place>,
    pub encrypt: bool,
    pub user: String,
    pub host: String,
    pub timezone: String,
    /// NVIDIA's driver is installed too, where there is a card for it.
    pub nvidia: bool,
}

impl Default for Answers {
    fn default() -> Answers {
        Answers {
            locale: String::new(),
            keyboard: None,
            disk: None,
            place: None,
            encrypt: false,
            user: String::new(),
            host: "skyarch".into(),
            timezone: String::new(),
            nvidia: false,
        }
    }
}

impl Answers {
    /// What is still wrong on `page`; None when the person can go on. The passwords and the
    /// disk's name have checks of their own, below.
    pub fn problem(&self, page: InstallPage) -> Option<String> {
        let missing = |missing: bool, what: &str| missing.then(|| what.to_owned());
        match page {
            InstallPage::Locale => missing(self.locale.is_empty(), "Choose a language.")
                .or_else(|| missing(self.keyboard.is_none(), "Choose a keyboard.")),
            InstallPage::Disk => missing(
                !self.disk.as_ref().is_some_and(|disk| disk.usable),
                "Choose a disk.",
            )
            .or_else(|| {
                let place = self.disk.as_ref().zip(self.place.as_ref());
                missing(
                    !place.is_some_and(|(disk, place)| disk.can_have(place)),
                    "Choose where on the disk skyarch goes.",
                )
            }),
            InstallPage::User => user_problem(&self.user).or_else(|| host_problem(&self.host)),
            InstallPage::Timezone => missing(self.timezone.is_empty(), "Choose a time zone."),
            _ => None,
        }
    }

    /// The name of the disk or partition that is erased, which the person types. None where nothing is.
    pub fn erases(&self) -> Option<&str> {
        match (self.disk.as_ref()?, self.place.as_ref()?) {
            (disk, Place::Disk) => Some(&disk.name),
            (_, Place::Free) => None,
            (_, Place::Partition(name)) => Some(name),
        }
    }

    /// Whether Windows is on this computer and stays, on this disk or another: then the person is told about
    /// Secure Boot and BitLocker.
    pub fn keeps_windows(&self, disks: &[Disk]) -> bool {
        disks.iter().any(|disk| {
            let is_erased = self.place == Some(Place::Disk)
                && self
                    .disk
                    .as_ref()
                    .is_some_and(|chosen| chosen.id == disk.id);
            disk.has_windows() && !is_erased
        })
    }

    /// The first page that isn't answered.
    pub fn unanswered(&self) -> Option<InstallPage> {
        InstallPage::ALL
            .iter()
            .copied()
            .find(|page| self.problem(*page).is_some())
    }

    /// As the first start's service takes them ([`crate::first_start`]). None without a keyboard.
    pub fn first_json(&self) -> Option<String> {
        let keyboard = self.keyboard.as_ref()?;
        let answers = json!({
            "user": self.user,
            "host": self.host,
            "locale": self.locale,
            "keyboard": { "layout": keyboard.layout, "variant": keyboard.variant },
            "timezone": self.timezone,
        });
        Some(answers.to_string())
    }

    /// As `Start` takes them; `typed` is the name of what is erased, by hand. None without a disk, a place on it or a
    /// keyboard.
    pub fn json(&self, typed: &str) -> Option<String> {
        let (disk, keyboard) = (self.disk.as_ref()?, self.keyboard.as_ref()?);
        let place = self.place.as_ref()?;
        let answers = json!({
            "disk": disk.name,
            "disk_id": disk.id,
            "place": place,
            "layout": disk.layout,
            "erase": typed,
            "encrypt": self.encrypt,
            "user": self.user,
            "host": self.host,
            "locale": self.locale,
            "keyboard": { "layout": keyboard.layout, "variant": keyboard.variant },
            "timezone": self.timezone,
            "nvidia": self.nvidia,
        });
        Some(answers.to_string())
    }
}

/// The way through the window: the person's own, and where the service's state takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Way {
    flow: Flow<InstallPage>,
    /// Where the person was in the review, while they are at the one page they went to change from
    /// there.
    review: Option<Flow<InstallPage>>,
    /// The person has seen the last failure and went on.
    left: bool,
}

impl Way {
    pub fn new() -> Way {
        let flow = Flow::new(InstallPage::ALL.to_vec(), InstallPage::Welcome);
        Way {
            flow: flow.expect("the window has pages"),
            review: None,
            left: false,
        }
    }

    pub fn flow(&self) -> &Flow<InstallPage> {
        &self.flow
    }

    pub fn page(&self) -> InstallPage {
        self.flow.page()
    }

    /// Whether the person came from the review to change this page, and goes back there next.
    pub fn is_changing(&self) -> bool {
        self.review.is_some() && !self.is_the_services()
    }

    /// Whether Back can be pressed. From a page changed, *Done* is the way back; but where that needs
    /// a network there may be none to be had, and the review is as it was.
    pub fn has_back(&self) -> bool {
        let stays = self.is_changing() && self.page() != InstallPage::Network;
        self.flow.can_go_back() && self.page() != InstallPage::Done && !stays
    }

    /// Whether the person has been through `page`.
    pub fn is_done(&self, page: InstallPage) -> bool {
        let at = self.review.as_ref().unwrap_or(&self.flow).page();
        (page as usize) < at.max(self.page()) as usize
    }

    /// To the next page the person fills in; not to the networks when `online` already. The review
    /// is the last: from there it is the service that goes on. Back to it from a page changed.
    pub fn next(&mut self, online: bool) {
        if self.is_the_services() {
            return;
        }
        if let Some(review) = self.review.take() {
            self.flow = review;
        } else if (self.page() as usize) < InstallPage::Review as usize {
            self.flow
                .advance(|page| online && page == InstallPage::Network);
        }
    }

    pub fn back(&mut self) {
        if self.is_the_services() {
            return;
        }
        if let Some(review) = self.review.take() {
            self.flow = review;
        } else {
            self.flow.back();
        }
    }

    /// To a page the person fills in: the review's *Change*, or one with a problem.
    pub fn go(&mut self, page: InstallPage) {
        if (page as usize) <= InstallPage::Review as usize {
            if self.page() == InstallPage::Review && page != InstallPage::Review {
                self.review = Some(self.flow.clone());
            }
            self.flow.go(page);
        }
    }

    /// Whether the page shown is what the service does, with nothing to fill in.
    pub fn is_the_services(&self) -> bool {
        matches!(self.page(), InstallPage::Progress | InstallPage::Done)
    }

    /// Takes in the service's state, whoever asked it to install. A confirmation that ran out or
    /// was cancelled leads back to where the person was, with their answers.
    pub fn told(&mut self, state: State, answers: &Answers) {
        self.left &= state == State::Failed;
        match state {
            State::Confirm | State::Installing => {
                self.flow.go(InstallPage::Progress);
            }
            // Over where it got to. Not again once the person left it: the service says so until
            // the next try.
            State::Failed => {
                if !self.left {
                    self.flow.go(InstallPage::Progress);
                }
            }
            State::Done => {
                self.flow.go(InstallPage::Done);
            }
            State::Ready if self.page() == InstallPage::Progress => self.leave(answers),
            State::Ready => {}
        }
    }

    /// After a failure: back to the review.
    pub fn retry(&mut self, answers: &Answers) {
        if self.page() == InstallPage::Progress {
            self.leave(answers);
            self.left = true;
        }
    }

    fn leave(&mut self, answers: &Answers) {
        // A window opened over somebody else's install has no answers yet.
        if !self.flow.back() {
            let to = answers.unanswered().map(|_| InstallPage::Welcome);
            *self = Way::new();
            self.flow.go(to.unwrap_or(InstallPage::Review));
        }
    }
}

impl Default for Way {
    fn default() -> Way {
        Way::new()
    }
}

/// Why this can't be a user's name.
pub fn user_problem(name: &str) -> Option<String> {
    let small = |c: char| c.is_ascii_lowercase() || c == '_';
    let problem = if name.is_empty() {
        "Choose a name to log in with."
    } else if !name.starts_with(small) {
        "Start it with a small letter."
    } else if !name
        .chars()
        .all(|c| small(c) || c.is_ascii_digit() || c == '-')
    {
        "Use small letters, digits, - and _ only."
    } else if name.len() > 31 {
        "Use at most 31 letters."
    } else if name == "root" {
        "root is the system's own."
    } else {
        return None;
    };
    Some(problem.into())
}

/// Why this can't be a computer's name.
pub fn host_problem(name: &str) -> Option<String> {
    let problem = if name.is_empty() {
        "Give the computer a name."
    } else if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        "Use letters, digits and - only."
    } else if name.starts_with('-') || name.ends_with('-') {
        "It can't start or end with -."
    } else if name.len() > 63 {
        "Use at most 63 letters."
    } else {
        return None;
    };
    Some(problem.into())
}

/// The most bytes of a password: two of them, escaped, fit what the service reads.
const LONGEST: usize = 1000;

/// Why this can't be a password, or its repetition isn't the same. The words never hold it.
pub fn password_problem(password: &str, again: &str) -> Option<&'static str> {
    if password.is_empty() {
        Some("Choose a password.")
    } else if password.chars().any(char::is_control) {
        Some("It has a character that can't be typed at the login.")
    } else if password.len() > LONGEST {
        Some("It is too long.")
    } else if password != again {
        Some("The two aren't the same.")
    } else {
        None
    }
}

/// What to say about a passphrase for the disk that could be hard to type at the start, when only
/// the plain text console's keyboard is there.
pub fn passphrase_hint(passphrase: &str) -> Option<&'static str> {
    (!passphrase.is_ascii()).then_some(
        "It has letters beyond a to z. When the computer starts, the keyboard may not have them.",
    )
}

/// The stages of an install, in order, as `Stage` of `ai.skyarch.Install1` names them.
pub const STAGES: [(&str, &str); 6] = [
    ("checking", "Checking the computer"),
    ("disk", "Preparing the disk"),
    ("base", "Installing the base system"),
    ("desktop", "Installing skyarch"),
    ("settings", "Setting it up"),
    ("finishing", "Finishing"),
];

/// Which stage it is, from 0.
pub fn stage(id: &str) -> usize {
    STAGES.iter().position(|(s, _)| *s == id).unwrap_or(0)
}

/// What comes after an install beside other systems, of which these are in skyarch's start menu.
pub fn after(menu: &[String]) -> String {
    let Some((last, first)) = menu.split_last() else {
        return "skyarch starts by itself from now on. The installer found no other system on this disk that its start \
                menu could offer. If there is one on this computer, choose it in the computer's own start menu (often \
                F12, F11 or Esc)."
            .into();
    };
    let (names, starts) = match first {
        [] => (format!("skyarch and {last}"), last.as_str()),
        _ => (
            format!("skyarch, {} and {last}", first.join(", ")),
            "another one",
        ),
    };
    format!(
        "At the start a menu lets you choose between {names}. If {starts} starts without asking, as after a large \
         Windows update, choose skyarch in the computer's own start menu (often F12, F11 or Esc), or put \
         \u{201c}Linux Boot Manager\u{201d} first in its settings."
    )
}

/// What a line of the installer means, in words for under the stage's name: `archinstall`'s and
/// pacman's lines, and the service's own. None for one that says nothing to most people; the details
/// have them all as they are.
pub fn said(line: &str) -> Option<String> {
    let line = line.trim();
    if let Some(list) = line.strip_prefix("Installing packages:") {
        let names: Vec<&str> = list.split('\'').skip(1).step_by(2).collect();
        return Some(match names[..] {
            [] => "Installing packages".into(),
            [name] => format!("Installing {name}"),
            _ => format!("Installing {} packages: {}", names.len(), names.join(", ")),
        });
    }
    // `Total ( 20/148)  560.9 MiB  7.67 MiB/s 00:11 [####---]  86%`, under the names of the packages.
    if let Some((count, rest)) = (line.strip_prefix("Total ("))
        .and_then(|rest| rest.split_once(')'))
        .filter(|(_, rest)| rest.ends_with('%'))
    {
        let (n, all) = count.split_once('/')?;
        let percent = rest.split_whitespace().next_back()?.trim_end_matches('%');
        return Some(format!(
            "Downloading the packages ({} of {}, {percent} %)",
            n.trim(),
            all.trim()
        ));
    }
    if let Some(time) = line.strip_prefix("Nothing new from archinstall for ") {
        return Some(format!("Still at it, with nothing new for {time}"));
    }
    // `( 12/345) installing firefox`
    let (count, step) = match line.strip_prefix('(').and_then(|rest| rest.split_once(')')) {
        Some((count, step)) => (count.split_once('/'), step.trim()),
        None => (None, line),
    };
    let count = count.map_or_else(String::new, |(n, all)| {
        format!(" ({} of {})", n.trim(), all.trim())
    });
    let step = step.trim_end_matches('.');
    // `downloading firefox` and pacman's own `firefox-146.0-1-x86_64 downloading`.
    let one = |name: &str| !name.is_empty() && !name.contains(char::is_whitespace);
    let downloaded = step
        .strip_prefix("downloading ")
        .or_else(|| step.strip_suffix(" downloading"));
    if let Some(file) = downloaded.map(str::trim).filter(|file| one(file)) {
        return Some(match file {
            "core" | "extra" | "multilib" | "tested" => "Downloading the list of packages".into(),
            _ => format!("Downloading {}{count}", package(file)),
        });
    }
    if let Some(name) = step.strip_prefix("installing ").filter(|name| one(name)) {
        return Some(format!("Installing {name}{count}"));
    }
    const LINES: &[(&str, &str)] = &[
        (
            "Waiting for the clock to be set",
            "Setting the clock from the network",
        ),
        (
            "The clock wasn't set",
            "The clock wasn't set from the network; going on",
        ),
        ("Making pacman's keyring", "Getting ready to check packages"),
        ("Starting device modifications", "Preparing the disk"),
        ("Starting installation", "Beginning with the base system"),
        ("Setting up swap on zram", "Setting up compressed memory"),
        (
            "Activating systemd-timesyncd",
            "Having the clock set from the network",
        ),
        ("Copying the networks", "Taking your networks along"),
        (
            "The new system is still open",
            "The new system's disk is still in use",
        ),
        (
            ":: Synchronizing package databases",
            "Downloading the list of packages",
        ),
        ("resolving dependencies", "Finding out what else is needed"),
        ("checking keyring", "Checking the packages"),
        ("checking package integrity", "Checking the packages"),
    ];
    let known = LINES.iter().find(|(start, _)| line.starts_with(start));
    known.map(|(_, words)| (*words).into())
}

/// A package's name, from that of its file: `firefox-146.0-1-x86_64`.
fn package(file: &str) -> &str {
    let file = file.split(".pkg.tar").next().unwrap_or(file);
    let name = ["-x86_64", "-any"]
        .iter()
        .find_map(|kind| file.strip_suffix(kind));
    // Its version and release come before that.
    name.and_then(|name| name.rsplitn(3, '-').nth(2))
        .unwrap_or(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk() -> Disk {
        let part = |name: &str, size, fs: &str, label: &str| Partition {
            name: name.into(),
            size,
            fs: fs.into(),
            label: label.into(),
            ..Partition::default()
        };
        Disk {
            name: "nvme0n1".into(),
            id: "1".into(),
            model: "Samsung SSD 990 PRO".into(),
            size: 2_000_398_934_016,
            removable: false,
            usable: true,
            why: String::new(),
            fs: String::new(),
            label: String::new(),
            partitions: vec![
                part("nvme0n1p1", 272_629_760, "vfat", "EFI system"),
                part("nvme0n1p2", 1_999_286_304_768, "ntfs", ""),
            ],
            ..Disk::default()
        }
    }

    fn answers() -> Answers {
        Answers {
            locale: "en_GB.UTF-8".into(),
            keyboard: Some(Xkb {
                layout: "gb".into(),
                variant: String::new(),
                options: "",
            }),
            disk: Some(disk()),
            place: Some(Place::Disk),
            encrypt: true,
            user: "ada".into(),
            host: "skyarch".into(),
            timezone: "Europe/London".into(),
            nvidia: false,
        }
    }

    #[test]
    fn a_disk_is_told_in_words() {
        let disk = disk();
        assert_eq!(disk.detail(), "2.0 TB · nvme0n1 · 2 partitions");
        assert_eq!(
            disk.holds(),
            "It has 2 partitions: EFI system (FAT, 273 MB), nvme0n1p2 (NTFS, 2.0 TB)."
        );
        assert_eq!(size(999_999_999_999), "1.0 TB");
        assert_eq!(size(500_107_862_016), "500 GB");
        assert_eq!(size(12), "12 B");
        assert_eq!(Disk::default().title(), "Disk");
        assert_eq!(Disk::default().holds(), "It is empty.");
        assert_eq!(Disk::default().detail(), "0 B ·  · empty");
    }

    /// Windows, photos and free space.
    fn shared() -> Disk {
        let part = |name: &str, size, fs: &str, label: &str, what: &str, usable| Partition {
            name: name.into(),
            size,
            fs: fs.into(),
            label: label.into(),
            what: what.into(),
            starts_windows: false,
            room: Room {
                size,
                usable,
                why: if usable {
                    String::new()
                } else {
                    "Windows is on it".into()
                },
            },
        };
        Disk {
            partitions: vec![
                part("nvme0n1p1", 104_857_600, "vfat", "SYSTEM", "start", false),
                part("nvme0n1p2", 16_777_216, "", "", "reserved", false),
                part("nvme0n1p3", 1_200_000_000_000, "ntfs", "", "windows", false),
                part(
                    "nvme0n1p4",
                    300_000_000_000,
                    "ntfs",
                    "Photos",
                    "files",
                    true,
                ),
            ],
            free: Room {
                size: 480_000_000_000,
                usable: true,
                why: String::new(),
            },
            layout: "as shown".into(),
            ..disk()
        }
    }

    #[test]
    fn what_stays_and_what_goes_is_told_in_words() {
        let disk = shared();
        assert_eq!(
            disk.contents(),
            "Start files (105 MB), Windows (1.2 TB), Photos (300 GB), 480 GB free"
        );
        assert_eq!(disk.stays(&Place::Free), "Start files, Windows and Photos");
        let photos = Place::Partition("nvme0n1p4".into());
        assert_eq!(disk.stays(&photos), "Start files and Windows");
        let part = disk.partition(&photos).unwrap();
        assert_eq!(part.detail(), "300 GB · nvme0n1p4 · NTFS");
        assert_eq!(part.holds(), "It holds files (NTFS).");
        assert_eq!(
            disk.partitions[2].detail(),
            "1.2 TB · nvme0n1p3 · Windows is on it"
        );
        assert_eq!(
            made(480_000_000_000, true),
            "Two partitions are made there: one to start from (1.1 GB), and one for skyarch and your files \
             (479 GB, encrypted)."
        );
    }

    #[test]
    fn where_on_the_disk_is_the_persons_to_say() {
        let mut all = answers();
        all.disk = Some(shared());
        all.place = shared().first_place();
        assert_eq!(all.place, None);
        assert_eq!(all.unanswered(), Some(InstallPage::Disk));
        assert_eq!(all.json(""), None);
        // The whole disk is the only way where nothing else can be used.
        assert_eq!(disk().first_place(), Some(Place::Disk));

        all.place = Some(Place::Partition("nvme0n1p3".into()));
        assert_eq!(
            all.unanswered(),
            Some(InstallPage::Disk),
            "Windows is on it"
        );
        all.place = Some(Place::Partition("nvme0n1p4".into()));
        assert_eq!((all.unanswered(), all.erases()), (None, Some("nvme0n1p4")));
        let read: serde_json::Value =
            serde_json::from_str(&all.json("nvme0n1p4").unwrap()).unwrap();
        assert_eq!(read["place"], json!({"partition": "nvme0n1p4"}));
        assert_eq!(read["layout"], "as shown");
        all.place = Some(Place::Free);
        assert_eq!((all.unanswered(), all.erases()), (None, None));

        let other = Disk {
            id: "2".into(),
            ..disk()
        };
        assert!(all.keeps_windows(&[shared(), other.clone()]));
        all.place = Some(Place::Disk);
        assert!(
            !all.keeps_windows(&[shared(), other.clone()]),
            "it goes with the disk"
        );
        all.disk = Some(other.clone());
        assert!(
            all.keeps_windows(&[shared(), other.clone()]),
            "it is on the other"
        );
        assert!(!all.keeps_windows(std::slice::from_ref(&other)));

        // Windows' partition is on a disk that can't be read, and it starts from this one.
        let mut start = shared();
        start.partitions.truncate(1);
        assert!(!all.keeps_windows(&[start.clone(), other.clone()]));
        start.partitions[0].starts_windows = true;
        assert!(all.keeps_windows(&[start, other]));
    }

    #[test]
    fn a_disk_used_whole_is_not_empty() {
        let whole = |fs: &str, label: &str| Disk {
            fs: fs.into(),
            label: label.into(),
            partitions: Vec::new(),
            ..disk()
        };
        let luks = whole("crypto_LUKS", "");
        assert!(luks.holds().contains("encrypted"));
        assert!(luks.detail().ends_with("encrypted"));
        for set in ["LVM2_member", "linux_raid_member"] {
            assert!(whole(set, "").holds().contains("LVM or RAID set"));
        }
        assert_eq!(
            whole("ext4", "Photos").holds(),
            "It holds files: Photos (ext4)."
        );
        assert_eq!(whole("ntfs", "").holds(), "It holds files (NTFS).");
        assert!(whole("ntfs", "").detail().ends_with("in use"));
        // Never the name udev has for it.
        for fs in ["crypto_LUKS", "LVM2_member", "linux_raid_member"] {
            assert!(!whole(fs, "").holds().contains(fs) && !whole(fs, "").detail().contains(fs));
        }
    }

    #[test]
    fn the_service_takes_the_window_along() {
        let all = answers();
        let mut way = Way::new();
        way.next(true);
        assert_eq!(way.page(), InstallPage::Disclaimer);
        way.next(true);
        way.next(true);
        // Online already: not to the networks.
        assert_eq!(way.page(), InstallPage::Disk);
        for _ in 0..9 {
            way.next(false);
        }
        assert_eq!(way.page(), InstallPage::Review);
        way.told(State::Ready, &all);
        assert_eq!(way.page(), InstallPage::Review);
        // The keys weren't held: back where the person was.
        way.told(State::Confirm, &all);
        assert_eq!(way.page(), InstallPage::Progress);
        way.back();
        way.next(true);
        assert_eq!(way.page(), InstallPage::Progress);
        way.told(State::Ready, &all);
        assert_eq!(way.page(), InstallPage::Review);
        way.told(State::Confirm, &all);
        way.told(State::Installing, &all);
        way.told(State::Failed, &all);
        assert_eq!(way.page(), InstallPage::Progress);
        way.retry(&all);
        assert_eq!(way.page(), InstallPage::Review);
        way.told(State::Failed, &all);
        assert_eq!(way.page(), InstallPage::Review);
        way.told(State::Installing, &all);
        way.told(State::Done, &all);
        assert_eq!(way.page(), InstallPage::Done);
        way.told(State::Ready, &all);
        assert_eq!(way.page(), InstallPage::Done);
    }

    #[test]
    fn one_page_changed_leads_back_to_the_review() {
        let all = answers();
        let mut way = Way::new();
        for _ in 0..9 {
            way.next(true);
        }
        assert!(way.is_done(InstallPage::Timezone) && !way.is_done(InstallPage::Review));
        let review = way.clone();
        for page in [
            InstallPage::Locale,
            InstallPage::Disk,
            InstallPage::Timezone,
        ] {
            way.go(page);
            assert!(way.page() == page && way.is_changing());
            // What comes after it was filled in all the same.
            assert!(way.is_done(InstallPage::Timezone) && !way.is_done(InstallPage::Review));
            way.next(false);
            assert_eq!(way, review);
            way.go(page);
            way.back();
            assert_eq!(way, review);
        }
        // The service refused for want of a network: there may be none to go on with.
        assert!(way.has_back());
        way.go(InstallPage::User);
        assert!(!way.has_back());
        way.next(false);
        way.go(InstallPage::Network);
        assert!(way.is_changing() && way.has_back());
        way.back();
        assert_eq!(way, review);
        // Another program's install comes in between.
        way.go(InstallPage::User);
        way.told(State::Confirm, &all);
        assert!(!way.is_changing());
        way.next(false);
        assert_eq!(way.page(), InstallPage::Progress);
        way.told(State::Ready, &all);
        assert!(way.page() == InstallPage::User && way.is_changing());
        way.next(false);
        assert_eq!(way, review);
        // The way there from the start is as before.
        way.back();
        assert!(way.page() == InstallPage::Timezone && !way.is_changing());
        way.next(false);
        assert_eq!(way, review);
        // Going nowhere changes nothing.
        way.go(InstallPage::Review);
        assert!(!way.is_changing());
    }

    #[test]
    fn the_start_menu_is_told_as_it_is() {
        let after = |menu: &[&str]| after(&menu.iter().map(|&m| m.into()).collect::<Vec<_>>());
        let windows = after(&["Windows"]);
        assert!(windows.contains("between skyarch and Windows. If Windows starts"));
        let two = after(&["Windows", "Fedora"]);
        assert!(two.contains("between skyarch, Windows and Fedora. If another one starts"));
        let none = after(&[]);
        assert!(
            !none.contains("choose between") && none.contains("F12"),
            "{none}"
        );
    }

    #[test]
    fn the_installers_lines_are_told_in_words() {
        for (line, words) in [
            (
                "Installing packages: ['base', 'sudo', 'linux']",
                "Installing 3 packages: base, sudo, linux",
            ),
            (
                "Installing packages: ['zram-generator']",
                "Installing zram-generator",
            ),
            ("Installing packages: []", "Installing packages"),
            ("downloading firefox...", "Downloading firefox"),
            (
                " ttf-inter-4.1-1-any downloading...",
                "Downloading ttf-inter",
            ),
            (" extra downloading...", "Downloading the list of packages"),
            (
                "( 12/345) installing skyarch-desktop",
                "Installing skyarch-desktop (12 of 345)",
            ),
            (
                "installing skyarch-desktop...",
                "Installing skyarch-desktop",
            ),
            (
                "Starting device modifications in 5...4...3...2...1",
                "Preparing the disk",
            ),
            (
                "Total ( 20/148)  560.9 MiB  7.67 MiB/s 00:11 [###################-----]  86%",
                "Downloading the packages (20 of 148, 86 %)",
            ),
            ("Making pacman's keyring", "Getting ready to check packages"),
            (
                "Nothing new from archinstall for 3 minutes",
                "Still at it, with nothing new for 3 minutes",
            ),
        ] {
            assert_eq!(said(line).as_deref(), Some(words), "{line}");
        }
        for raw in [
            "",
            "Traceback (most recent call last):",
            "(3/9) Reloading system manager configuration...",
            "Running /usr/bin/genfstab",
            "Total Installed Size:  9000.00 MiB",
            "Total (",
            "(",
        ] {
            assert_eq!(said(raw), None, "{raw}");
        }
    }

    #[test]
    fn an_install_somebody_else_began_shows_too() {
        let nothing = Answers::default();
        let mut way = Way::new();
        way.told(State::Confirm, &nothing);
        assert_eq!(way.page(), InstallPage::Progress);
        way.told(State::Ready, &nothing);
        assert_eq!(way.page(), InstallPage::Welcome);
        // Opened again after it failed.
        let mut way = Way::new();
        way.told(State::Failed, &nothing);
        assert_eq!(way.page(), InstallPage::Progress);
        way.retry(&nothing);
        assert_eq!(way.page(), InstallPage::Welcome);
    }

    #[test]
    fn a_disk_is_suggested_only_where_there_is_no_choice() {
        let mut other = disk();
        other.name = "sda".into();
        assert_eq!(suggested(&[disk()]).unwrap().name, "nvme0n1");
        assert_eq!(suggested(&[disk(), other.clone()]), None);
        other.usable = false;
        assert_eq!(suggested(&[other, disk()]).unwrap().name, "nvme0n1");
        let stick = Disk {
            removable: true,
            ..disk()
        };
        assert_eq!(suggested(&[stick]), None);
        assert_eq!(suggested(&[]), None);
    }

    #[test]
    fn each_page_says_what_it_misses() {
        assert_eq!(Answers::default().unanswered(), Some(InstallPage::Locale));
        let all = answers();
        assert_eq!(all.unanswered(), None);
        let mut gone = answers();
        gone.disk = Some(Disk {
            usable: false,
            ..disk()
        });
        assert_eq!(gone.unanswered(), Some(InstallPage::Disk));
        let mut nobody = answers();
        nobody.user = "Ada".into();
        assert_eq!(nobody.unanswered(), Some(InstallPage::User));
    }

    #[test]
    fn names_are_checked_as_the_service_does() {
        for good in ["ada", "a", "_ada", "ada-l", "ada2"] {
            assert_eq!(user_problem(good), None, "{good}");
        }
        for bad in ["", "Ada", "2ada", "a b", "a:b", "root", "-a", "ä", "a\n"] {
            assert!(user_problem(bad).is_some(), "{bad:?}");
        }
        assert!(user_problem(&"a".repeat(32)).is_some());
        for good in ["skyarch", "Ada-PC", "7"] {
            assert_eq!(host_problem(good), None, "{good}");
        }
        for bad in ["", "a b", "-a", "a-", "a.b", "ä"] {
            assert!(host_problem(bad).is_some(), "{bad:?}");
        }
    }

    #[test]
    fn a_password_is_typed_twice_and_never_repeated_in_words() {
        assert_eq!(password_problem("hunter2", "hunter2"), None);
        for (password, again) in [
            ("", ""),
            ("hunter2", "hunter3"),
            ("hunter2", ""),
            ("hun\tter2", "hun\tter2"),
        ] {
            let words = password_problem(password, again).unwrap();
            assert!(!words.contains("hunter"));
        }
        assert!(password_problem(&"a".repeat(1001), &"a".repeat(1001)).is_some());
        assert_eq!(passphrase_hint("correct horse"), None);
        assert!(passphrase_hint("größe").is_some());
    }

    #[test]
    fn the_answers_go_without_any_password() {
        let json = answers().json("nvme0n1").unwrap();
        let read: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(read["erase"], "nvme0n1");
        assert_eq!(read["disk_id"], "1");
        assert_eq!(read["keyboard"]["layout"], "gb");
        assert_eq!(read["place"], "disk");
        assert_eq!(read.as_object().unwrap().len(), 12);
        assert_eq!(read["nvidia"], false);
        assert_eq!(Answers::default().json("sda"), None);
        assert_eq!((stage("desktop"), stage("unheard of")), (3, 0));
    }
}
