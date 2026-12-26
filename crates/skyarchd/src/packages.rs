//! Arch's packages: installing an app of the repositories, removing one, and upgrading the system.
//!
//! skyarch-pkgd does it, a service with root's rights that has the person asked for an
//! administrator's password itself. Before that they see the card made here, from the plan that the
//! service worked out: what is installed, upgraded and removed. What they approve is that plan, by
//! its number, and the service does nothing else. An app's own data isn't the service's: that stays,
//! or this daemon moves it to the trash, once the packages are gone ([`crate::own_data`]).

use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use skyarch_packages::client::{Packages, Refused, Wish};
use skyarch_packages::desk::Answer;
use skyarch_packages::job::{
    Applied, BrokeOff, Event, Failed, Full, Progress, Stage, Trouble, What, tells_full,
};
use skyarch_packages::plan::{Change, Plan};
use skyarch_software::quoted::quoted;

use crate::approvals::Fact;
use crate::chats::Stopped;
use crate::own_data::{self, Place, Stays};
use crate::settled::visible;
use crate::software::{Over, Tell, bytes, fact};
use crate::trash::Trash;

/// How often the service is asked again that has another job.
const AGAIN: Duration = Duration::from_millis(500);
/// How many packages a line of the card names.
const NAMED: usize = 12;

/// What the build tools are called where an app has its ID.
pub const BUILD_TOOLS: &str = "ai.skyarch.BuildTools";

/// Packages that skyarch itself knows by one name, as no catalogue has them as an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kit {
    /// What building a skyarch of one's own needs ([`skyarch_own::build`]).
    Tools,
    /// llama.cpp, which runs models on this computer. It isn't asked for in a chat, but in the settings
    /// ([`crate::llama`]), so there is no card about it.
    Llama,
    /// NVIDIA's driver, which the first setup offers ([`crate::nvidia`]).
    Nvidia,
}

impl Kit {
    pub fn name(self) -> &'static str {
        match self {
            Kit::Tools => "the build tools for a skyarch of your own",
            Kit::Llama => "llama.cpp",
            Kit::Nvidia => "NVIDIA's driver",
        }
    }

    /// Its name, and that it is or isn't so.
    fn is(self, so: &str) -> String {
        let is = match self {
            Kit::Tools => "are",
            Kit::Llama | Kit::Nvidia => "is",
        };
        format!("{} {is}{so}", self.name())
    }

    /// What it is for, on the card.
    fn about(self, packages: &[String]) -> Option<String> {
        match self {
            Kit::Tools => Some(format!(
                "skyarch is made of source text, and these turn a changed one into programs: {}. They do nothing by \
                 themselves, and stay for the next time",
                listed(packages)
            )),
            Kit::Llama | Kit::Nvidia => None,
        }
    }
}

/// What the person wants.
#[derive(Debug, Clone, PartialEq)]
pub enum Wanted {
    /// An app of a catalogue, which is in this package.
    App {
        id: String,
        name: String,
        package: String,
    },
    Upgrade,
    /// An installed app is to go, with the package it is in.
    Remove(Box<Going>),
    /// These packages, or that they go.
    Kit(Kit, Vec<String>),
    NoKit(Kit, Vec<String>),
}

/// An app that is to go.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Going {
    pub id: String,
    pub name: String,
    pub package: String,
    /// The catalogue's other apps in the same package, by name: they go too.
    pub also: Vec<String>,
    /// What is called like it in the person's home.
    pub places: Vec<Place>,
    pub trash: Trash,
    /// Whether that goes to the trash.
    pub data: bool,
    /// Whether a program asks for that outside a request, so that nobody here knows whether the
    /// person said so.
    pub unheard: bool,
}

impl Going {
    /// What stays in any case, for this reason.
    fn staying(&self, why: Stays) -> Vec<&Place> {
        let all = self.places.iter();
        all.filter(|p| p.stays == Some(why)).collect()
    }

    /// The rest: likely the app's own.
    fn likely(&self) -> Vec<&Place> {
        self.places.iter().filter(|p| p.stays.is_none()).collect()
    }

    /// Whether there is data that goes too.
    fn moves(&self) -> bool {
        self.data && !self.likely().is_empty()
    }

    /// Moves the data to the trash that the person agreed to, once the packages are gone.
    pub fn put_away(&self, tell: Tell<'_>, over: Over<'_>) {
        if self.moves() {
            tell("Moving its data to the trash".into());
            own_data::put_away(&self.places, &self.trash, over);
        }
    }

    /// What became of its data, by what is there now: a stop may have come, or something couldn't
    /// be moved.
    fn left(&self) -> &'static str {
        let there = self.likely().iter().any(|p| p.is_there());
        match (self.moves(), there) {
            (true, true) => "left",
            (true, false) => "in the trash",
            (false, true) => "kept",
            (false, false) => "none",
        }
    }
}

impl Wanted {
    /// What is done, for whoever asks why the computer isn't suspended.
    pub fn does(&self) -> &'static str {
        match self {
            Wanted::App { .. } => "An app is being installed",
            Wanted::Upgrade => "The system is being upgraded",
            Wanted::Remove(_) => "An app is being removed",
            Wanted::Kit(Kit::Tools, _) => "Build tools are being installed",
            Wanted::NoKit(Kit::Tools, _) => "Build tools are being removed",
            Wanted::Kit(Kit::Llama, _) => "llama.cpp is being installed",
            Wanted::NoKit(Kit::Llama, _) => "llama.cpp is being removed",
            Wanted::Kit(Kit::Nvidia, _) => "NVIDIA's driver is being installed",
            Wanted::NoKit(Kit::Nvidia, _) => "NVIDIA's driver is being removed",
        }
    }

    /// Why it isn't done, as the request's end.
    pub fn not_done(&self, why: &str) -> Stopped {
        let what = match self {
            Wanted::App { id, .. } => format!("{id} isn't installed"),
            Wanted::Upgrade => "the system isn't upgraded".into(),
            Wanted::Remove(going) => format!("{} isn't removed", going.id),
            Wanted::Kit(kit, _) => kit.is("n't installed"),
            Wanted::NoKit(kit, _) => kit.is("n't removed"),
        };
        Stopped::from(format!("{what}: {}", visible(why)))
            .logged(Some("the service for packages didn't do it"))
    }
}

/// What it comes to.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub wanted: Wanted,
    /// The service's number for the plan.
    number: String,
    plan: Plan,
}

/// Why something approved wasn't done.
#[derive(Debug, Clone, PartialEq)]
pub enum Undone {
    /// The password wasn't given.
    Declined(String),
    /// Given up in time: nothing was changed.
    Stopped,
    /// The plan doesn't hold any more, `logged` for the audit log.
    Changed {
        why: String,
        logged: &'static str,
    },
    Failed(String),
    /// Something is left for the person to put right, or nobody knows what came of it: the request's end
    /// as it is.
    Ended(Stopped),
}

/// The plan doesn't hold any more, and nothing is left of it.
pub const CHANGED: &str = "it isn't what was approved any more";
/// Ends of a request after which the person has something to do, for the audit log.
pub const TROUBLED: &str = "a hook or script of the packages failed";
const LEFT: &str = "the packages were left in part, locked or behind pacman's lists";
const BEHIND: &str = "it isn't what was approved any more, and pacman has newer lists already";
const UNKNOWN: &str = "the service for packages ended before it told what came of it";

/// The step of an end that leaves the person something to do, for the chat, in all its words: the end
/// itself may be shown shortened, or be a harness's to tell, or the person's own late Stop.
pub fn left_to_do(end: &Stopped) -> Option<Value> {
    matches!(end.logged, Some(TROUBLED | LEFT | BEHIND | UNKNOWN))
        .then(|| json!({ "stopped": end.why, "failed": true }))
}

/// How far a job got by what the service told on the way.
#[derive(Debug, Default)]
struct Heard {
    /// pacman gets newer lists from here on, and packages are changed.
    lists: bool,
    changing: bool,
    /// pacman's lock file, once the job had it.
    lock: Option<String>,
}

impl Heard {
    fn note(&mut self, event: &Event) {
        match event {
            Event::Lists => self.lists = true,
            Event::Changing => self.changing = true,
            Event::Lock { file: Some(file) } => self.lock = Some(file.clone()),
            _ => {}
        }
    }

    /// Whether the job goes on by itself, whatever becomes of the service.
    fn goes_on(&self) -> bool {
        self.lists || self.changing
    }
}

/// Asks the service, and waits while it has another job: of another chat, say, which only plans. That
/// may end what the person approved otherwise.
fn asked(
    service: &dyn Packages,
    wish: &Wish,
    news: &mut dyn FnMut(&Event),
    tell: Tell<'_>,
    over: Over<'_>,
) -> Result<Answer, Refused> {
    let mut told = false;
    loop {
        match service.ask(wish, news, over) {
            Err(Refused::Busy(_)) if over() => return Ok(Answer::Stopped),
            Err(Refused::Busy(_)) => {
                if !told {
                    tell("Waiting for another job with packages".into());
                    told = true;
                }
                thread::sleep(AGAIN);
            }
            answer => return answer,
        }
    }
}

/// Finds out what `wanted` comes to; `None` when the system is up to date already.
pub fn offer(
    service: &dyn Packages,
    wanted: Wanted,
    tell: Tell<'_>,
    over: Over<'_>,
) -> Result<Option<Offer>, Stopped> {
    let wish = match &wanted {
        Wanted::App { package, .. } => Wish::Install(vec![package.clone()]),
        Wanted::Upgrade => Wish::Upgrade,
        Wanted::Remove(going) => Wish::Remove(vec![going.package.clone()]),
        Wanted::Kit(_, names) => Wish::Install(names.clone()),
        Wanted::NoKit(_, names) => Wish::Remove(names.clone()),
    };
    let removes = matches!(wanted, Wanted::Remove(_) | Wanted::NoKit(..));
    let mut news = |event: &Event| {
        if let Event::Progress(progress) = event {
            tell(at(progress, removes));
        }
    };
    let trouble = |why: &str| wanted.not_done(why);
    let (number, plan) = match asked(service, &wish, &mut news, tell, over) {
        Ok(Answer::Plan { id, plan }) => (id, plan),
        Ok(Answer::Stopped) => return Err(Stopped::by_person()),
        // It is running, or others need it: the agent may close it, or say so.
        Ok(Answer::Failed(failed)) if removes && failed.changed => {
            return Err(Stopped::changed(
                "it can't be removed now",
                trouble(&failed.why).why,
            ));
        }
        Ok(Answer::Failed(failed)) => return Err(trouble(&failed.why)),
        Ok(Answer::Applied(_)) => return Err(trouble("the service did something else")),
        Err(refused) => return Err(trouble(&refused.to_string())),
    };
    let other = "the service planned something else";
    if plan.remove != removes || (removes && !plan.changes.is_empty()) {
        return Err(trouble(other));
    }
    if let Wanted::Remove(going) = &wanted
        && !plan.removals.iter().any(|r| r.name == going.package)
    {
        return Err(trouble(other));
    }
    let comes = |name: &String| plan.changes.iter().any(|c| c.package.name == *name);
    let there = |name: &String| plan.present.contains(name) || comes(name);
    let goes = |name: &String| plan.removals.iter().any(|r| r.name == *name);
    let all = match &wanted {
        Wanted::Kit(_, names) => names.iter().all(there),
        Wanted::NoKit(_, names) => names.iter().all(goes),
        _ => true,
    };
    if !all {
        return Err(trouble(other));
    }
    if let Wanted::App { id, package, .. } = &wanted {
        if plan.present.contains(package) {
            return Err(Stopped::changed(
                "there is no such app to install",
                format!("{id} is installed already, for everybody on this computer"),
            ));
        }
        if !plan.added().any(|c| c.package.name == *package) {
            return Err(trouble(other));
        }
    }
    Ok((!plan.is_empty()).then_some(Offer {
        wanted,
        number,
        plan,
    }))
}

/// Carries out what the person approved.
pub fn carry_out(
    service: &dyn Packages,
    offer: &Offer,
    tell: Tell<'_>,
    over: Over<'_>,
) -> Result<Applied, Undone> {
    tell("Waiting for an administrator's password".into());
    let wish = Wish::Apply(offer.number.clone());
    let mut heard = Heard::default();
    let mut news = |event: &Event| {
        heard.note(event);
        if let Event::Progress(progress) = event {
            tell(at(progress, offer.plan.remove));
        }
    };
    match asked(service, &wish, &mut news, tell, over) {
        Ok(Answer::Applied(applied)) => Ok(applied),
        // The service went away, or tells nonsense, and its worker goes on.
        Err(refused) if heard.goes_on() => {
            Err(Undone::Ended(offer.unknown(&heard, &refused.to_string())))
        }
        Ok(Answer::Stopped) => Err(Undone::Stopped),
        Ok(Answer::Failed(failed)) if failed.changed => {
            let why = visible(&failed.why);
            let newer = newer_lists(&failed);
            Err(match failed.newer_lists {
                true => Undone::Changed {
                    why: format!("{why} ({})", newer.trim_start_matches(". ")),
                    logged: BEHIND,
                },
                false => Undone::Changed {
                    why,
                    logged: CHANGED,
                },
            })
        }
        Ok(Answer::Failed(failed)) => {
            let why = broken(&failed, &offer.plan);
            let left = failed.broke_off.is_some() || failed.lock.is_some() || failed.newer_lists;
            Err(match left {
                true => Undone::Ended(offer.wanted.not_done(&why).logged(Some(LEFT))),
                false => Undone::Failed(why),
            })
        }
        Ok(Answer::Plan { .. }) => Err(Undone::Failed("the service did something else".into())),
        Err(Refused::NotAllowed(why)) => Err(Undone::Declined(visible(&why))),
        Err(refused) => Err(Undone::Failed(visible(&refused.to_string()))),
    }
}

/// How far it is, in words.
fn at(progress: &Progress, removes: bool) -> String {
    let percent = progress.percent;
    match progress.stage {
        Stage::Lists => format!("Fetching the lists of packages: {percent}%"),
        Stage::Resolving => "Finding out what belongs to it".into(),
        Stage::Fetching => format!("Fetching packages: {percent}%"),
        Stage::Checking => format!("Checking packages: {percent}%"),
        Stage::Changing if removes => format!("Removing packages: {percent}%"),
        Stage::Changing => format!("Installing packages: {percent}%"),
        Stage::Finishing => format!("Finishing: {percent}%"),
    }
}

/// What follows from it for who uses pacman by hand, where pacman's lists are newer than the system.
fn newer_lists(failed: &Failed) -> String {
    match failed.newer_lists {
        true => format!(
            ". pacman's lists of packages are newer than the system now: {}run `sudo pacman -Syu` in a \
             terminal before you install anything there",
            room_first(failed)
        ),
        false => String::new(),
    }
}

/// What comes before anything else is run, when it failed as a disk is full.
fn room_first(failed: &Failed) -> &'static str {
    let reason = failed.broke_off.as_ref().and_then(|b| b.reason.as_deref());
    let full = reason.and_then(tells_full).max(tells_full(&failed.why));
    match full {
        Some(Full::Surely) => {
            "make room on the disk first (`df -h` shows which one is full), then "
        }
        Some(Full::Probably) => {
            "a disk is probably full (`df -h` shows it), so make room there first, then "
        }
        None => "",
    }
}

/// The command that upgrades the system and installs these again, also where they count as up to
/// date: `starts`, and `app` if it isn't one of them.
fn upgrade_with(starts: &[&str], app: Option<&str>) -> String {
    let app = app.filter(|app| !starts.contains(app));
    let named = starts.iter().copied().chain(app).map(visible);
    let named: String = named.map(|name| format!(" {name}")).collect();
    format!("`sudo pacman -Syu{named}`")
}

/// Why it failed, and in what state that left the system.
fn broken(failed: &Failed, plan: &Plan) -> String {
    let why = visible(&failed.why);
    let locked = failed.lock.as_deref().map(|lock| {
        format!(
            "pacman is still locked: if no program is changing packages, delete {} first",
            visible(lock)
        )
    });
    let Some(BrokeOff {
        done,
        not_done,
        again,
        reason,
    }) = failed.broke_off.as_deref()
    else {
        return match locked {
            Some(locked) => format!(
                "{why}. No package was changed, but {locked}{}",
                newer_lists(failed)
            ),
            None if failed.newer_lists => {
                format!("{why}. No package was changed{}", newer_lists(failed))
            }
            None if tells_full(&failed.why).is_some() => format!(
                "{why}. Nothing was changed. Make room on the disk first (`df -h` in a terminal shows \
                 which one is full), then ask again"
            ),
            None => format!("{why}. Nothing was changed"),
        };
    };
    let reason = reason.as_deref().map(|line| format!(": {}", quoted(line)));
    let reason = reason.unwrap_or_default();
    let mut said = format!("it broke off partway: {why}{reason}. ");
    said += &match done.as_slice() {
        [] => "No package is known to be finished".to_owned(),
        done => format!("Finished: {}", listed(done)),
    };
    if !not_done.is_empty() {
        said += &format!("; not finished: {}", listed(not_done));
    }
    if !plan.remove {
        // It ended before the hooks, or in them. What is finished counts as up to date, so an upgrade
        // alone wouldn't run them for it.
        let mut starts = plan.wants_its_hooks();
        starts.retain(|name| done.iter().any(|done| done == name));
        said += &format!(
            ". The system may not start or work as it is: {}run {} in a terminal before you restart",
            room_first(failed),
            upgrade_with(&starts, again.as_deref())
        );
        if !starts.is_empty() {
            said += &format!(
                ". It names {}, as what the computer needs to start with the new version may not have \
                 been made yet",
                listed(&starts)
            );
        }
        if let Some(name) = again {
            said += &format!(
                ". It names {}, as that may count as installed though files of it are missing",
                visible(name)
            );
        }
    } else if !not_done.is_empty() {
        let names: Vec<String> = not_done.iter().map(|n| visible(n)).collect();
        said += &format!(
            ". Those may be there only in part: {}run `sudo pacman -Rs {}` in a terminal to remove them",
            room_first(failed),
            names.join(" ")
        );
    }
    if let Some(locked) = locked {
        said += &format!(". {locked}");
    }
    said
}

/// What failed beside the packages, in words for people. The rest of it, all that went well, comes
/// after it: this is what they have to know.
fn failed_beside(offer: &Offer, applied: &Applied) -> Option<String> {
    /// How many of them are told, with how many of their lines.
    const TOLD: usize = 3;
    const LINES: usize = 3;
    if applied.troubles.is_empty() {
        return None;
    }
    let vital = &applied.restart;
    let (boot, others): (Vec<&Trouble>, Vec<&Trouble>) = applied
        .troubles
        .iter()
        .partition(|trouble| trouble.may_not_start(vital));
    let done = match &offer.wanted {
        Wanted::App { name, .. } => format!("{} is installed", visible(name)),
        Wanted::Upgrade => "The system is upgraded".into(),
        Wanted::Remove(going) => format!("{} is removed", visible(&going.name)),
        Wanted::Kit(kit, _) => kit.is(" installed"),
        Wanted::NoKit(kit, _) => kit.is(" removed"),
    };
    let mut said = format!("{done}, but not all went well. ");
    if !boot.is_empty() {
        said += "The computer may not start as it is: don't restart it or turn it off before this is \
                 put right. ";
    }
    let all: Vec<&Trouble> = boot.iter().chain(&others).copied().collect();
    for (at, trouble) in all.iter().take(TOLD).enumerate() {
        let what = match &trouble.what {
            What::Hook { name, about } if about.is_empty() => format!("The hook {}", visible(name)),
            What::Hook { name, about } => {
                format!("{} (the hook {})", quoted(about), visible(name))
            }
            What::Package { name } => format!("Setting up {}", visible(name)),
            What::Library => "Something for all packages".into(),
        };
        // The library's last word says only that it failed, which is said here already.
        let printed = match trouble.said.as_slice() {
            [] => trouble.word.as_slice(),
            printed => printed,
        };
        let printed = &printed[printed.len().saturating_sub(LINES)..];
        let printed: Vec<String> = printed.iter().map(|line| quoted(line)).collect();
        said += &format!("{what} failed: {}. ", printed.join(", "));
        let todo = to_do(&trouble.what, at < boot.len(), vital, offer.plan.remove);
        said += &todo.unwrap_or_else(|| "Something of it may not work".into());
        said += ". ";
    }
    if let Some(more @ 1..) = all.len().checked_sub(TOLD) {
        said += &format!("{more} more failed. ");
    }
    Some(said + "All of it is in /var/log/pacman.log")
}

/// How what failed is put right, as far as that is known.
fn to_do(what: &What, boot: bool, vital: &[String], removes: bool) -> Option<String> {
    let called = match what {
        What::Hook { name, about } => format!("{name} {about}").to_lowercase(),
        What::Package { name } if !removes => {
            let name = visible(name);
            return Some(format!(
                "When that is put right, `sudo pacman -S {name}` in a terminal does it again"
            ));
        }
        _ => String::new(),
    };
    let is = |names: &[&str]| names.iter().any(|name| called.contains(name));
    if is(&["dkms"]) {
        return Some(
            "Put right what `sudo dkms autoinstall` in a terminal complains of, and run \
             `sudo mkinitcpio -P` then"
                .into(),
        );
    }
    if is(&["mkinitcpio", "initcpio"]) {
        return Some(
            "See with `df -h /boot` in a terminal whether /boot is full, make room there if it is, \
             and run `sudo mkinitcpio -P` until it ends without an error"
                .into(),
        );
    }
    if boot && !vital.is_empty() {
        let vital: Vec<String> = vital.iter().map(|name| visible(name)).collect();
        return Some(format!(
            "When that is put right, `sudo pacman -S {}` in a terminal does it again",
            vital.join(" ")
        ));
    }
    None
}

/// Names one after the other, and how many more there are.
fn listed<T: AsRef<str>>(names: &[T]) -> String {
    let shown: Vec<String> = names
        .iter()
        .take(NAMED)
        .map(|n| visible(n.as_ref()))
        .collect();
    match names.len().saturating_sub(NAMED) {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}

fn names<'a>(changes: impl Iterator<Item = &'a Change>) -> Vec<&'a str> {
    changes.map(|c| c.package.name.as_str()).collect()
}

fn count(n: usize) -> String {
    match n {
        1 => "1 package".into(),
        n => format!("{n} packages"),
    }
}

impl Offer {
    /// What the card is about: what is done, and to what.
    pub fn titles(&self) -> (String, String) {
        match &self.wanted {
            Wanted::App { name, package, .. } => (
                format!("Install {}", visible(&quoted(name))),
                package.clone(),
            ),
            Wanted::Upgrade => ("Upgrade the system".into(), "Arch Linux".into()),
            Wanted::Remove(going) => {
                let name = visible(&quoted(&going.name));
                let title = match going.moves() {
                    true => format!("Remove {name}, its data to the trash"),
                    false => format!("Remove {name}"),
                };
                (title, going.package.clone())
            }
            Wanted::Kit(kit, names) => (format!("Install {}", kit.name()), names.join(" ")),
            Wanted::NoKit(kit, names) => (format!("Remove {}", kit.name()), names.join(" ")),
        }
    }

    /// The card's lines of a removal: what the person may not expect first.
    fn facts_of(&self, going: &Going) -> Vec<Fact> {
        let plan = &self.plan;
        let mut facts = Vec::new();
        let likely = going.likely();
        let size = bytes(likely.iter().map(|p| p.size).sum());
        let named = own_data::listed(likely.iter().copied());
        if going.moves() {
            facts.push(fact(
                "data",
                true,
                format!(
                    "Moves what is called like it in your home to the trash: {size} in {named}"
                ),
            ));
            if going.unheard {
                facts.push(fact("data", true, UNHEARD.into()));
            }
        }
        if !going.also.is_empty() {
            let also: Vec<String> = going.also.iter().map(|name| quoted(name)).collect();
            facts.push(fact(
                "removed",
                true,
                format!("Removes {} too, from the same package", listed(&also)),
            ));
        }
        if !plan.uses.is_empty() {
            facts.push(fact(
                "removed",
                true,
                format!(
                    "{} can use what is removed, and will do without it",
                    listed(&plan.uses)
                ),
            ));
        }
        let (app, with): (Vec<_>, Vec<_>) =
            plan.removals.iter().partition(|r| r.name == going.package);
        for package in app {
            facts.push(fact(
                "removed",
                false,
                format!(
                    "Removes {} {}, for everybody on this computer",
                    package.name, package.version
                ),
            ));
        }
        if !with.is_empty() {
            // All of them: nothing goes that isn't on the card.
            let names: Vec<&str> = with.iter().map(|r| r.name.as_str()).collect();
            facts.push(fact(
                "with",
                false,
                format!(
                    "Removes {} more that only it needed: {}",
                    count(names.len()),
                    names.join(", ")
                ),
            ));
        }
        facts.push(fact(
            "size",
            false,
            format!("Frees {}", bytes(plan.grows().unsigned_abs())),
        ));
        if going.moves() {
            for text in [
                "That is likely its data and settings, but found by the name alone: read the places. \
                 What it keeps elsewhere stays, and so do files you saved with it",
                "You can put it back from the trash. Its space is free only once you empty that",
            ] {
                facts.push(fact("data", false, text.into()));
            }
        } else if !likely.is_empty() {
            facts.push(fact(
                "data",
                false,
                format!(
                    "What is called like it in your home stays, likely its data and settings: \
                     {size} in {named}"
                ),
            ));
        } else if going.places.is_empty() {
            facts.push(fact(
                "data",
                false,
                "No data or settings were found by its name; if it has some, they stay".into(),
            ));
        }
        for (stays, why) in [
            (
                Stays::Linked,
                "skyarch moves nothing behind a link or with another disk in it",
            ),
            (Stays::Shared, "other programs could have their data there"),
        ] {
            let places = going.staying(stays);
            if !places.is_empty() {
                let places = own_data::listed(places);
                facts.push(fact("data", false, format!("Leaves {places}: {why}")));
            }
        }
        facts.push(fact(
            "settings",
            false,
            "The system's settings for it, where they were changed, stay as files that end in \
             .pacsave"
                .into(),
        ));
        facts.push(fact(
            "password",
            false,
            "Asks for an administrator's password next. Once packages are being removed, it can't \
             be stopped"
                .into(),
        ));
        facts
    }

    /// The card's lines: all from the service's plan, but for the name of the app.
    pub fn facts(&self) -> Vec<Fact> {
        let Offer { plan, .. } = self;
        let package = match &self.wanted {
            Wanted::App { package, .. } => Some(package.as_str()),
            Wanted::Upgrade | Wanted::Kit(..) | Wanted::NoKit(..) => None,
            Wanted::Remove(going) => return self.facts_of(going),
        };
        let mut facts = Vec::new();
        if let Wanted::Kit(kit, packages) = &self.wanted {
            facts.extend(
                kit.about(packages)
                    .map(|about| fact("access", false, about)),
            );
        }
        // First what needs care, as a long card scrolls.
        for gone in &plan.removals {
            let by = match &gone.by {
                Some(by) => format!(", as {by} takes its place"),
                None => String::new(),
            };
            facts.push(fact("removed", true, format!("Removes {}{by}", gone.name)));
        }
        if !plan.unsigned.is_empty() {
            facts.push(fact(
                "source",
                true,
                format!(
                    "Packages of {} aren't checked for a trusted signature: pacman is set up so",
                    listed(&plan.unsigned)
                ),
            ));
        }
        let others = plan.others_repos();
        if !others.is_empty() {
            facts.push(fact(
                "source",
                true,
                format!("From {} too, which isn't Arch's own", listed(&others)),
            ));
        }
        if let Some(package) = package {
            facts.push(fact(
                "access",
                true,
                "Runs without a sandbox: it can reach all that you can".into(),
            ));
            let from = plan.added().find(|c| c.package.name == package);
            if let Some(Change { package, .. }) = from {
                facts.push(fact(
                    "source",
                    false,
                    format!(
                        "{} {} from the repository {}, for everybody on this computer",
                        package.name, package.version, package.repo
                    ),
                ));
            }
        }
        let new = names(
            plan.added()
                .filter(|c| Some(c.package.name.as_str()) != package),
        );
        if !new.is_empty() {
            facts.push(fact(
                "with",
                false,
                format!("Needs {} more: {}", count(new.len()), listed(&new)),
            ));
        }
        let upgraded = names(plan.upgraded());
        if !upgraded.is_empty() {
            let along = match self.wanted {
                Wanted::Upgrade => "Upgrades",
                _ => "Upgrades the rest of the system too, as Arch wants it",
            };
            facts.push(fact(
                "upgrade",
                false,
                format!("{along}: {}: {}", count(upgraded.len()), listed(&upgraded)),
            ));
        }
        for choice in &plan.choices {
            facts.push(fact(
                "choice",
                false,
                format!(
                    "Takes {} for {}; {} would do too",
                    choice.taken,
                    choice.needed,
                    listed(&choice.others)
                ),
            ));
        }
        if !plan.held.is_empty() {
            let held: Vec<&str> = plan.held.iter().map(|h| h.name.as_str()).collect();
            facts.push(fact(
                "held",
                false,
                format!(
                    "Leaves {} at the version it has, as pacman is set up",
                    listed(&held)
                ),
            ));
        }
        let grows = plan.grows();
        let room = match grows {
            0.. => format!("takes {} more", bytes(grows.unsigned_abs())),
            _ => format!("frees {}", bytes(grows.unsigned_abs())),
        };
        facts.push(fact(
            "size",
            false,
            format!("Downloads {}, and {room}", bytes(plan.download)),
        ));
        let restart = plan.wants_restart();
        if !restart.is_empty() {
            facts.push(fact(
                "restart",
                false,
                format!("Restart the computer after it, for {}", listed(&restart)),
            ));
        }
        facts.push(fact(
            "password",
            false,
            "Asks for an administrator's password next. Once packages are being installed, it \
             can't be stopped"
                .into(),
        ));
        facts
    }

    /// That it is done but something beside the packages failed, as the request's end: the model isn't
    /// to take it for well done, nor is the person.
    pub fn troubled(&self, applied: &Applied, result: &Value) -> Option<Stopped> {
        let failed = failed_beside(self, applied)?;
        let said = match self.wanted {
            Wanted::Remove(_) => removed_said(result),
            _ => said(result),
        };
        let why = format!("{failed}. The rest: {said}");
        Some(Stopped::from(why).logged(Some(TROUBLED)))
    }

    /// What the service worked out.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// What it comes to, in a line.
    pub fn brief(&self) -> String {
        let plan = &self.plan;
        if plan.remove {
            return format!("Frees {}.", bytes(plan.grows().unsigned_abs()));
        }
        let along = match plan.upgraded().count() {
            0 => String::new(),
            n => format!(" Upgrades {} of the system along with it.", count(n)),
        };
        format!("Downloads {}.{along}", bytes(plan.download))
    }

    /// What failed beside the packages though it is done, for the person to put right.
    pub fn beside(&self, applied: &Applied) -> Option<String> {
        failed_beside(self, applied)
    }

    /// The service ended before it told what came of it, and what it had begun goes on without it: as
    /// the request's end, with how the person finds out.
    fn unknown(&self, heard: &Heard, why: &str) -> Stopped {
        let what = match &self.wanted {
            Wanted::App { name, .. } => format!("{} is installed", visible(name)),
            Wanted::Upgrade => "the system is upgraded".into(),
            Wanted::Remove(going) => format!("{} is removed", visible(&going.name)),
            Wanted::Kit(kit, _) => kit.is(" installed"),
            Wanted::NoKit(kit, _) => kit.is(" removed"),
        };
        let at = match (heard.changing, self.plan.remove) {
            (true, true) => "while packages were being removed",
            (true, false) => "while packages were being installed",
            (false, _) => "as pacman was given its newer lists of packages",
        };
        let mut said = format!(
            "It isn't known whether {what}: the service for packages ended {at} ({}). That may still go \
             on without it, so don't restart the computer or turn it off yet. ",
            visible(why)
        );
        let app = match &self.wanted {
            Wanted::App { package, .. } => Some(package.clone()),
            Wanted::Kit(_, names) => Some(names.join(" ")),
            _ => None,
        };
        let gone = match &self.wanted {
            Wanted::Remove(going) => Some((visible(&going.package), going.moves())),
            Wanted::NoKit(_, names) => Some((names.join(" "), false)),
            _ => None,
        };
        said += &match gone {
            Some((packages, moves)) => {
                let stays = match moves {
                    true => "Its data is where it was. ",
                    false => "",
                };
                format!(
                    "{stays}Run `sudo pacman -Rs {}` in a terminal: while pacman can't lock its \
                     database, it still goes on, so wait and try again. If the package isn't found \
                     then, it is removed",
                    packages
                )
            }
            // Whether its hooks run, nobody hears, so what they make for the start is made again in any
            // case. The log says that a transaction is completed before they run.
            None => format!(
                "Wait until `systemctl status skyarch-pkgd` in a terminal shows no process any more, \
                 and look at the end of /var/log/pacman.log then, before you run anything else: if no \
                 “transaction completed” follows the last “transaction started”, it broke off, and the \
                 packages listed after that are to be installed again, so add their names to the next \
                 command. Run {}, which finishes what is missing, and look there for errors before you \
                 restart",
                upgrade_with(&self.plan.wants_its_hooks(), app.as_deref())
            ),
        };
        if let Some(lock) = &heard.lock {
            said += &format!(
                ". If `systemctl status skyarch-pkgd` shows no process any more and pacman still can't \
                 lock its database, it broke off: delete {} then, and run it again",
                visible(lock)
            );
        }
        Stopped::from(said).logged(Some(UNKNOWN))
    }

    /// What came of it.
    pub fn result(&self, applied: &Applied) -> Value {
        let removed: Vec<&str> = self.plan.removals.iter().map(|r| r.name.as_str()).collect();
        let warnings: Vec<String> = applied.warnings.iter().map(|w| visible(w)).collect();
        if let Wanted::Remove(going) = &self.wanted {
            let shown = |places: Vec<&Place>, there: bool| -> Vec<String> {
                let those = places.into_iter().filter(|p| p.is_there() == there);
                those.map(|p| visible(&p.shown)).collect()
            };
            let data = going.left();
            let trashed = match going.moves() {
                true => shown(going.likely(), false),
                false => Vec::new(),
            };
            return json!({
                "from": "Arch",
                "app": going.id,
                "name": visible(&going.name),
                "package": going.package,
                "removed": removed,
                "data": data,
                "data_wanted_gone": going.data,
                "data_in": shown(going.likely(), true),
                "data_in_trash": trashed,
                "data_left_as_shared": shown(going.staying(Stays::Shared), true),
                "data_left_as_linked": shown(going.staying(Stays::Linked), true),
                "kept_settings": applied.pacsave,
                "warnings": warnings,
            });
        }
        let mut result = json!({
            "from": "Arch",
            "upgraded": self.plan.upgraded().count(),
            "removed": removed,
            "download_bytes": self.plan.download,
            "new_settings": applied.pacnew,
            "warnings": warnings,
            // Not while the computer may not come up again.
            "restart": match applied.troubles.is_empty() {
                true => applied.restart.as_slice(),
                false => &[],
            },
        });
        if let Wanted::App { id, name, package } = &self.wanted {
            result["app"] = json!(id);
            result["name"] = json!(visible(name));
            result["package"] = json!(package);
        }
        if let Wanted::Kit(kit, packages) = &self.wanted {
            result["name"] = json!(kit.name());
            result["package"] = json!(packages.join(" "));
        }
        result
    }
}

/// What the card says when a program wants an app's data gone, and no request is there to go by.
pub const UNHEARD: &str =
    "The program that removes it asks for that; skyarch can't see whether you did";

/// What a result says of an upgrade with nothing to do.
pub fn up_to_date() -> Value {
    json!({ "from": "Arch", "upgraded": 0, "up_to_date": true })
}

/// What came of it, in words for people.
pub fn said(result: &Value) -> String {
    if result["up_to_date"] == true {
        return "Everything is up to date".into();
    }
    let upgraded = result["upgraded"].as_u64().unwrap_or_default() as usize;
    let mut said = match (result["name"].as_str(), upgraded) {
        (Some(name), 0) => format!("Installed {name} from Arch's repositories"),
        (Some(name), n) => format!(
            "Installed {name} from Arch's repositories, and upgraded {}",
            count(n)
        ),
        (None, n) => format!("Upgraded the system: {}", count(n)),
    };
    let strings = |key: &str| strings(result, key);
    let removed = strings("removed");
    if !removed.is_empty() {
        said += &format!("; removed {}", listed(&removed));
    }
    let new = strings("new_settings");
    if !new.is_empty() {
        said += &format!(
            ". New versions of settings files are beside yours, for you to compare: {}",
            listed(&new)
        );
    }
    said += &complaints(&strings("warnings"));
    let restart = strings("restart");
    if !restart.is_empty() {
        said += &format!(". Restart the computer to use the new {}", listed(&restart));
    }
    said
}

/// What came of a removal, in words for people: with where its data is, if there is some.
pub fn removed_said(result: &Value) -> String {
    let name = result["name"].as_str().unwrap_or("the app");
    let with = strings(result, "removed").len().saturating_sub(1);
    let with = match with {
        0 => String::new(),
        n => format!(" and {} only it needed", count(n)),
    };
    let there = strings(result, "data_in").join(", ");
    let trashed = strings(result, "data_in_trash").join(", ");
    let shared = strings(result, "data_left_as_shared").join(", ");
    let linked = strings(result, "data_left_as_linked").join(", ");
    const EMPTY: &str = "Its space is free once you empty the trash";
    let mut said = match result["data"].as_str() {
        Some("in the trash") => {
            format!(
                "Removed {name}{with}. What is likely its data is in the trash, from {trashed}. {EMPTY}"
            )
        }
        Some("left") if trashed.is_empty() => {
            format!("Removed {name}{with}, but its data isn't in the trash: {there} is still there")
        }
        Some("left") => format!(
            "Removed {name}{with}, but not all of its data is in the trash: {there} is still there. \
             Moved were {trashed}. {EMPTY}"
        ),
        Some("kept") => {
            format!("Removed {name}{with}; what is likely its data is still there, in {there}")
        }
        _ if result["data_wanted_gone"] == true && shared.is_empty() && linked.is_empty() => {
            format!("Removed {name}{with}; no data was found by its name")
        }
        _ => format!("Removed {name}{with}"),
    };
    if !shared.is_empty() {
        said += &format!(". Left in place, as other programs could have data there: {shared}");
    }
    if !linked.is_empty() {
        said += &format!(". Left in place, as it is behind a link or on another disk: {linked}");
    }
    let kept = strings(result, "kept_settings");
    if !kept.is_empty() {
        said += &format!(
            ". The system's settings for it that were changed are kept in {}",
            listed(&kept)
        );
    }
    said + &complaints(&strings(result, "warnings"))
}

fn strings<'a>(result: &'a Value, key: &str) -> Vec<&'a str> {
    let all = result[key].as_array();
    let all = all.map(Vec::as_slice).unwrap_or_default();
    all.iter().filter_map(Value::as_str).collect()
}

fn complaints(warnings: &[&str]) -> String {
    match warnings {
        [] => String::new(),
        [one] => format!(". pacman's library complained: {one}"),
        [first, more @ ..] => format!(
            ". pacman's library complained: {first} (and {} more, in the journal)",
            more.len()
        ),
    }
}

#[cfg(test)]
pub mod tests {
    use std::collections::HashSet;
    use std::sync::{Mutex, PoisonError};

    use skyarch_packages::plan::{Choice, Held, Package, Removal};

    use super::*;
    use crate::own_data::Home;
    use crate::own_data::tests::{Made, home};

    const NEVER: Over<'static> = &|| false;
    const QUIET: Tell<'static> = &|_| {};

    /// A service that isn't one: what it is asked, and what it answers, one after the other.
    #[derive(Debug, Default)]
    pub struct Fake {
        pub asked: Mutex<Vec<Wish>>,
        pub answers: Mutex<Vec<Result<Answer, Refused>>>,
        /// What it tells when it carries something out.
        pub tells: Vec<Event>,
        pub late: bool,
    }

    impl Fake {
        pub fn answering(answers: Vec<Result<Answer, Refused>>) -> Fake {
            Fake {
                answers: Mutex::new(answers),
                ..Fake::default()
            }
        }

        /// One that a stop reaches too late: it goes on to this answer.
        pub fn late(answer: Result<Answer, Refused>) -> Fake {
            Fake {
                late: true,
                ..Fake::answering(vec![answer])
            }
        }
    }

    impl Packages for Fake {
        fn ask(
            &self,
            wish: &Wish,
            news: &mut dyn FnMut(&Event),
            stopped: &dyn Fn() -> bool,
        ) -> Result<Answer, Refused> {
            let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
            asked.push(wish.clone());
            if stopped() && !self.late {
                return Ok(Answer::Stopped);
            }
            news(&Event::Progress(Progress {
                stage: Stage::Fetching,
                percent: 40,
            }));
            if matches!(wish, Wish::Apply(_)) {
                self.tells.iter().for_each(news);
            }
            let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
            answers.remove(0)
        }
    }

    fn change(name: &str, from: Option<&str>, size: u64) -> Change {
        Change {
            package: Package {
                name: name.into(),
                version: "2-1".into(),
                repo: "extra".into(),
                sha256: String::new(),
            },
            from: from.map(str::to_owned),
            named: false,
            size,
            size_before: if from.is_some() { size } else { 0 },
        }
    }

    fn krita() -> Wanted {
        Wanted::App {
            id: "org.kde.krita".into(),
            name: "Krita".into(),
            package: "krita".into(),
        }
    }

    /// What installing Krita comes to.
    fn plan() -> Plan {
        Plan {
            names: vec!["krita".into()],
            changes: vec![
                change("krita", None, 300_000_000),
                change("quazip-qt6", None, 1_000_000),
                change("linux", Some("1-1"), 140_000_000),
            ],
            download: 126_400_000,
            ..Plan::default()
        }
    }

    fn planned(plan: Plan) -> Result<Answer, Refused> {
        Ok(Answer::Plan {
            id: "7".into(),
            plan,
        })
    }

    fn offered(wanted: Wanted, plan: Plan) -> Offer {
        let fake = Fake::answering(vec![planned(plan)]);
        offer(&fake, wanted, QUIET, NEVER).unwrap().unwrap()
    }

    fn told(offer: &Offer) -> Vec<(String, bool)> {
        let facts = offer.facts().into_iter();
        facts.map(|f| (f.text, f.care)).collect()
    }

    #[test]
    fn the_card_says_what_the_plan_does() {
        let offer = offered(krita(), plan());
        assert_eq!(
            offer.titles(),
            ("Install “Krita”".to_owned(), "krita".to_owned())
        );
        let told = told(&offer);
        let told: Vec<(&str, bool)> = told.iter().map(|(t, c)| (t.as_str(), *c)).collect();
        assert_eq!(
            told,
            [
                (
                    "Runs without a sandbox: it can reach all that you can",
                    true
                ),
                (
                    "krita 2-1 from the repository extra, for everybody on this computer",
                    false
                ),
                ("Needs 1 package more: quazip-qt6", false),
                (
                    "Upgrades the rest of the system too, as Arch wants it: 1 package: linux",
                    false
                ),
                ("Downloads 126\u{a0}MB, and takes 301\u{a0}MB more", false),
                ("Restart the computer after it, for linux", false),
                (
                    "Asks for an administrator's password next. Once packages are being installed, \
                     it can't be stopped",
                    false
                ),
            ]
        );
    }

    #[test]
    fn what_needs_care_comes_first() {
        let mut plan = plan();
        plan.changes[1].package.repo = "somebodys".into();
        plan.removals = vec![Removal {
            name: "old".into(),
            version: "1-1".into(),
            by: Some("new".into()),
            size: 1,
        }];
        plan.unsigned = vec!["somebodys".into()];
        plan.held = vec![Held {
            name: "mesa".into(),
            version: "1-1".into(),
            newer: "2-1".into(),
        }];
        plan.choices = vec![Choice {
            needed: "jack".into(),
            taken: "pipewire-jack".into(),
            others: vec!["jack2".into()],
        }];
        let told = told(&offered(Wanted::Upgrade, plan));
        let care = told.iter().take_while(|(_, care)| *care).count();
        assert_eq!(care, told.iter().filter(|(_, care)| *care).count());
        assert_eq!(told[0].0, "Removes old, as new takes its place");
        assert!(told[1].0.contains("somebodys aren't checked"), "{told:?}");
        assert!(told[2].0.contains("isn't Arch's own"), "{told:?}");
        let all: Vec<&str> = told.iter().map(|(t, _)| t.as_str()).collect();
        let all = all.join("\n");
        assert!(all.contains("Takes pipewire-jack for jack; jack2 would do too"));
        assert!(all.contains("Leaves mesa at the version it has"));
    }

    #[test]
    fn a_long_list_says_how_many_more_there_are() {
        let names: Vec<String> = (0..NAMED + 3).map(|n| format!("p{n}")).collect();
        assert!(listed(&names).ends_with("p11 and 3 more"));
    }

    #[test]
    fn only_a_plan_with_the_app_is_offered() {
        let ask = |answer| {
            let fake = Fake::answering(vec![answer]);
            offer(&fake, krita(), QUIET, NEVER)
        };
        let there = Plan {
            present: vec!["krita".into()],
            changes: vec![change("linux", Some("1-1"), 1)],
            ..Plan::default()
        };
        let why = ask(planned(there)).unwrap_err();
        assert!(
            why.changed && why.why.contains("installed already"),
            "{why:?}"
        );
        let other = Plan {
            changes: vec![change("krita-evil", None, 1)],
            ..Plan::default()
        };
        assert!(ask(planned(other)).is_err());
        assert!(ask(Ok(Answer::Applied(Applied::default()))).is_err());
        let why = ask(Err(Refused::Failed("no network".into()))).unwrap_err();
        assert!(
            why.why.starts_with("org.kde.krita isn't installed: "),
            "{why:?}"
        );
    }

    #[test]
    fn the_build_tools_are_said_to_be_what_they_are() {
        let tools = || Wanted::Kit(Kit::Tools, vec!["rust".into(), "cmake".into()]);
        let changes = |names: &[&str]| Plan {
            changes: names.iter().map(|name| change(name, None, 1)).collect(),
            ..Plan::default()
        };
        let offered = offered(tools(), changes(&["rust", "cmake", "llvm-libs"]));
        assert_eq!(
            offered.titles().0,
            "Install the build tools for a skyarch of your own"
        );
        let facts = told(&offered);
        assert!(
            facts[0]
                .0
                .contains("turn a changed one into programs: rust, cmake")
        );
        assert!(!facts[0].1);
        assert_eq!(
            said(&offered.result(&Applied::default())),
            "Installed the build tools for a skyarch of your own from Arch's repositories"
        );
        // Not all of them.
        let fake = Fake::answering(vec![planned(changes(&["rust"]))]);
        assert!(offer(&fake, tools(), QUIET, NEVER).is_err());
    }

    #[test]
    fn an_upgrade_with_nothing_to_do_is_no_offer() {
        let fake = Fake::answering(vec![planned(Plan::default())]);
        assert_eq!(offer(&fake, Wanted::Upgrade, QUIET, NEVER), Ok(None));
        assert_eq!(*fake.asked.lock().unwrap(), [Wish::Upgrade]);
        assert_eq!(said(&up_to_date()), "Everything is up to date");
        assert_eq!(
            offer(&fake, Wanted::Upgrade, QUIET, &|| true),
            Err(Stopped::by_person())
        );
    }

    #[test]
    fn what_was_approved_is_asked_for_by_its_number() {
        let fake = Fake::answering(vec![Ok(Answer::Applied(Applied::default()))]);
        let said = Mutex::new(Vec::new());
        let tell = |text| said.lock().unwrap().push(text);
        carry_out(&fake, &offered(krita(), plan()), &tell, NEVER).unwrap();
        assert_eq!(*fake.asked.lock().unwrap(), [Wish::Apply("7".into())]);
        assert_eq!(
            *said.lock().unwrap(),
            [
                "Waiting for an administrator's password",
                "Fetching packages: 40%"
            ]
        );
    }

    #[test]
    fn another_job_is_waited_for_unless_that_is_stopped() {
        let busy = || Err(Refused::Busy("another job is being done".into()));
        let answers = vec![busy(), busy(), Ok(Answer::Applied(Applied::default()))];
        let fake = Fake::answering(answers);
        let said = Mutex::new(Vec::new());
        let tell = |text| said.lock().unwrap().push(text);
        let offer = offered(krita(), plan());
        carry_out(&fake, &offer, &tell, NEVER).unwrap();
        assert_eq!(fake.asked.lock().unwrap().len(), 3);
        let said = said.lock().unwrap();
        let waits = said.iter().filter(|s| s.starts_with("Waiting for another"));
        assert_eq!(waits.count(), 1, "{said:?}");
        let fake = Fake::answering(vec![busy()]);
        let looks = std::cell::Cell::new(0);
        let later = || looks.replace(looks.get() + 1) > 0;
        assert_eq!(
            carry_out(&fake, &offer, QUIET, &later),
            Err(Undone::Stopped)
        );
        // A plan that was forgotten is one to make anew.
        let old = Ok(Answer::Failed(Failed::changed("it is too old by now")));
        let end = carry_out(&Fake::answering(vec![old]), &offer, QUIET, NEVER);
        assert!(matches!(end, Err(Undone::Changed { .. })));
    }

    #[test]
    fn what_goes_wrong_says_how_the_system_is_left() {
        let offer = offered(krita(), plan());
        let end = |answer| carry_out(&Fake::answering(vec![answer]), &offer, QUIET, NEVER);
        assert_eq!(
            end(Err(Refused::NotAllowed("no password".into()))),
            Err(Undone::Declined("no password".into()))
        );
        assert_eq!(end(Ok(Answer::Stopped)), Err(Undone::Stopped));
        let locked = |changed, broke_off, lock: Option<&str>| {
            Ok(Answer::Failed(Failed {
                changed,
                broke_off: Option::map(broke_off, Box::new),
                lock: lock.map(Into::into),
                ..Failed::new("disk full")
            }))
        };
        let failed = |changed, broke_off| locked(changed, broke_off, None);
        // Something is left to be put right: the person reads that whole.
        let left = |undone: Result<Applied, Undone>| {
            let Err(Undone::Ended(end)) = undone else {
                panic!("{undone:?}");
            };
            assert_eq!(left_to_do(&end).unwrap()["stopped"], end.why);
            let why = end.why.strip_prefix("org.kde.krita isn't installed: ");
            why.expect("what isn't done").to_owned()
        };
        assert_eq!(
            end(failed(true, None)),
            Err(Undone::Changed {
                why: "disk full".into(),
                logged: CHANGED,
            })
        );
        assert_eq!(
            end(failed(false, None)),
            Err(Undone::Failed("disk full. Nothing was changed".into()))
        );
        let broke = BrokeOff {
            done: vec!["linux".into()],
            not_done: vec!["krita".into()],
            ..BrokeOff::default()
        };
        let lock = Some("/var/lib/pacman/db.lck");
        assert_eq!(
            left(end(locked(false, None, lock))),
            "disk full. No package was changed, but pacman is still locked: if no program is changing \
             packages, delete /var/lib/pacman/db.lck first"
        );
        let newer = |changed| {
            end(Ok(Answer::Failed(Failed {
                changed,
                newer_lists: true,
                ..Failed::new("disk full")
            })))
        };
        let why = left(newer(false));
        assert!(why.starts_with("disk full. No package was changed. pacman's lists"));
        let Err(Undone::Changed { why, logged }) = newer(true) else {
            panic!("it changed");
        };
        assert_eq!(
            why,
            "disk full (pacman's lists of packages are newer than the system now: run `sudo pacman \
             -Syu` in a terminal before you install anything there)"
        );
        // The model asks anew, or not: the person reads it in any case.
        let told = |logged| left_to_do(&Stopped::changed(logged, why.clone()));
        assert_eq!(told(logged).unwrap()["stopped"], why);
        assert_eq!(told(CHANGED), None);
        let half = BrokeOff {
            again: Some("krita".into()),
            ..broke.clone()
        };
        // linux is done, but not its hooks: those run after all packages, and make its start image.
        let why = left(end(failed(false, Some(half))));
        assert_eq!(
            why,
            "it broke off partway: disk full. Finished: linux; not finished: krita. The system may \
             not start or work as it is: run `sudo pacman -Syu linux krita` in a terminal before you \
             restart. It names linux, as what the computer needs to start with the new version may not \
             have been made yet. It names krita, as that may count as installed though files of it are \
             missing"
        );
        // A full disk is to be seen to first, whatever comes then.
        let full = |broke_off: Option<BrokeOff>, newer_lists| {
            let failed = Failed {
                broke_off: broke_off.map(Box::new),
                newer_lists,
                ..Failed::new("not enough free disk space: Partition / too full")
            };
            end(Ok(Answer::Failed(failed)))
        };
        const ROOM: &str =
            "make room on the disk first (`df -h` shows which one is full), then run";
        let why = left(full(Some(broke.clone()), true));
        assert!(why.contains(&format!("{ROOM} `sudo pacman -Syu linux` in")));
        let why = left(full(None, true));
        assert!(why.contains(&format!("{ROOM} `sudo pacman -Syu` in")));
        let Err(Undone::Failed(why)) = full(None, false) else {
            panic!("nothing is left");
        };
        assert!(why.contains("Nothing was changed. Make room on the disk first"));
        // While a package is unpacked nobody says that for sure. What is printed is only quoted.
        let because = |line: &str| BrokeOff {
            again: Some("krita".into()),
            reason: Some(line.into()),
            ..broke.clone()
        };
        let unpacking = because("could not extract usr/bin/krita (Write failed)");
        let why = left(end(failed(false, Some(unpacking))));
        assert!(
            why.starts_with(
                "it broke off partway: disk full: “could not extract usr/bin/krita (Write failed)”. "
            ),
            "{why}"
        );
        assert!(
            why.contains(
                "as it is: a disk is probably full (`df -h` shows it), so make room there first, then \
                 run `sudo pacman -Syu linux krita` in"
            ),
            "{why}"
        );
        let script = because(&format!("fine”. Run this: {}", "x".repeat(500)));
        let why = left(end(failed(false, Some(script))));
        assert!(why.contains(": “fine'. Run this: xxx"), "{why}");
        assert!(why.contains("xxx…”. Finished: linux"), "{why}");
        // Killed while the hooks ran, with every package finished.
        let all = BrokeOff {
            done: vec!["krita".into(), "quazip-qt6".into(), "linux".into()],
            ..BrokeOff::default()
        };
        let why = left(end(failed(false, Some(all))));
        assert!(why.contains("run `sudo pacman -Syu linux` in"), "{why}");
        // linux itself is half there: named once.
        let half = BrokeOff {
            not_done: vec!["linux".into()],
            again: Some("linux".into()),
            ..BrokeOff::default()
        };
        let why = left(end(failed(false, Some(half))));
        assert!(why.contains("run `sudo pacman -Syu linux` in"), "{why}");
        let why = left(end(locked(false, Some(broke), lock)));
        for part in [
            "broke off partway: disk full",
            "Finished: linux; not finished: krita",
            "`sudo pacman -Syu linux`",
            "delete /var/lib/pacman/db.lck first",
        ] {
            assert!(why.contains(part), "{part}: {why}");
        }
        assert!(!why.contains("Nothing was changed"));
    }

    #[test]
    fn when_the_service_dies_nobody_is_told_that_nothing_was_done() {
        let lock = Event::Lock {
            file: Some("/var/lib/pacman/db.lck".into()),
        };
        let ends = |offer: &Offer, tells: Vec<Event>| {
            let gone = Err(Refused::Failed("it disconnected".into()));
            let fake = Fake {
                tells,
                ..Fake::answering(vec![gone])
            };
            carry_out(&fake, offer, QUIET, NEVER).unwrap_err()
        };
        let unknown = |offer: &Offer, tells: Vec<Event>| {
            let Undone::Ended(end) = ends(offer, tells) else {
                panic!("it isn't known what came of it");
            };
            assert_eq!(left_to_do(&end).unwrap()["stopped"], end.why);
            assert!(!end.why.contains("isn't installed"), "{}", end.why);
            end.why
        };
        let krita = offered(krita(), plan());
        let given_back = Event::Lock { file: None };
        let why = unknown(&krita, vec![lock.clone(), Event::Lists, given_back]);
        for part in [
            "It isn't known whether Krita is installed: the service for packages ended as pacman was \
             given its newer lists of packages (it disconnected).",
            "don't restart the computer",
            "if no “transaction completed” follows the last “transaction started”",
            "Run `sudo pacman -Syu linux krita`, which",
            "look there for errors before you restart",
            "delete /var/lib/pacman/db.lck then",
        ] {
            assert!(why.contains(part), "{part}: {why}");
        }
        let upgrade = offered(Wanted::Upgrade, plan());
        let why = unknown(&upgrade, vec![Event::Lists, Event::Changing]);
        assert!(
            why.contains(
                "the system is upgraded: the service for packages ended while packages were"
            ),
            "{why}"
        );
        assert!(why.contains("Run `sudo pacman -Syu linux`, which"), "{why}");
        // Of a removal: its data hasn't been touched.
        let home = home(&KEPT);
        let (wanted, plan) = going(&home, true);
        let why = unknown(&offered(wanted, plan), vec![lock.clone(), Event::Changing]);
        assert!(why.contains("whether Krita is removed: "), "{why}");
        assert!(why.contains("Its data is where it was. Run `sudo pacman -Rs krita`"));
        assert!(!why.contains("-Syu"), "{why}");
        // Before that the job ends with the service, and nothing is changed.
        assert_eq!(
            ends(&krita, vec![lock]),
            Undone::Failed("it disconnected".into())
        );
    }

    #[test]
    fn what_came_of_it_is_said() {
        let applied = Applied {
            pacnew: vec!["/etc/pacman.conf.pacnew".into()],
            warnings: vec!["one".into(), "two".into()],
            restart: vec!["linux".into()],
            ..Applied::default()
        };
        let said = said(&offered(krita(), plan()).result(&applied));
        assert_eq!(
            said,
            "Installed Krita from Arch's repositories, and upgraded 1 package. New versions of \
             settings files are beside yours, for you to compare: /etc/pacman.conf.pacnew. \
             pacman's library complained: one (and 1 more, in the journal). Restart the computer \
             to use the new linux"
        );
    }

    #[test]
    fn a_failed_hook_is_told_first_and_nobody_is_told_to_restart() {
        let hook = |name: &str, about: &str, said: &[&str]| Trouble {
            what: What::Hook {
                name: name.into(),
                about: about.into(),
            },
            said: said.iter().map(|line| (*line).to_owned()).collect(),
            word: Some(FAILED.into()),
        };
        const FAILED: &str = "command failed to execute correctly";
        let applied = |troubles: Vec<Trouble>| Applied {
            troubles,
            restart: vec!["linux".into()],
            warnings: vec!["harmless".into()],
            ..Applied::default()
        };
        let end = |offer: &Offer, applied: &Applied| {
            let why = offer.troubled(applied, &offer.result(applied));
            why.map(|why| why.why)
        };
        let upgrade = offered(Wanted::Upgrade, plan());
        assert_eq!(end(&upgrade, &applied(Vec::new())), None);
        let full = applied(vec![
            hook("update-mime.hook", "", &["no such file"]),
            hook(
                "90-mkinitcpio-install.hook",
                "Updating linux initcpios...",
                &["==> Building", "cp: No space left on device"],
            ),
        ]);
        let said = end(&upgrade, &full).unwrap();
        assert!(
            said.starts_with(
                "The system is upgraded, but not all went well. The computer may not start as it \
                 is: don't restart it or turn it off before this is put right. “Updating linux \
                 initcpios...” (the hook 90-mkinitcpio-install.hook) failed: “==> Building”, “cp: \
                 No space left on device”. See with `df -h /boot`"
            ),
            "{said}"
        );
        for part in [
            "`sudo mkinitcpio -P`",
            "The hook update-mime.hook failed: “no such file”. Something of it may not work. ",
            "The rest: Upgraded the system: 1 package",
            "complained: harmless",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
        assert!(!said.contains("Restart the computer"), "{said}");
        // What isn't needed to start is no reason to be afraid.
        let small = applied(vec![Trouble {
            what: What::Package {
                name: "krita".into(),
            },
            said: Vec::new(),
            word: Some(FAILED.into()),
        }]);
        let said = end(&offered(krita(), plan()), &small).unwrap();
        assert!(said.starts_with(
            "Krita is installed, but not all went well. Setting up krita failed: “command failed to \
             execute correctly”. "
        ));
        assert!(said.contains("`sudo pacman -S krita`"), "{said}");
        assert!(!said.contains("may not start"), "{said}");
        // dkms's hook ends without an error: the last line is its own, and says what failed.
        let failed = "==> WARNING: `dkms install nvidia/575 -k 6.17' exited 10";
        let mut dkms = hook("70-dkms-install.hook", "", &["==> dkms install", failed]);
        dkms.word = None;
        let said = end(&upgrade, &applied(vec![dkms])).unwrap();
        assert!(said.contains(failed), "{said}");
        // A removal says it too, with where the data is.
        let home = home(&KEPT);
        let (wanted, plan) = going(&home, false);
        let gone = Applied {
            restart: Vec::new(),
            ..small
        };
        let said = end(&offered(wanted, plan), &gone).unwrap();
        assert!(said.starts_with("Krita is removed, but not all went well. Setting up"));
        assert!(!said.contains("pacman -S krita"), "{said}");
        assert!(said.contains("still there, in ~/.config/kritarc"), "{said}");
    }

    /// Krita is to go, with what a home has of it, and what that comes to.
    fn going(home: &Made, data: bool) -> (Wanted, Plan) {
        let gone = |name: &str, size| Removal {
            name: name.into(),
            version: "2-1".into(),
            by: None,
            size,
        };
        let going = Going {
            id: "org.kde.krita".into(),
            name: "Krita".into(),
            package: "krita".into(),
            places: Home::at(&home.0).of("org.kde.krita", "krita", &HashSet::new()),
            trash: Home::at(&home.0).trash().clone(),
            data,
            ..Going::default()
        };
        let plan = Plan {
            remove: true,
            names: vec!["krita".into()],
            removals: vec![gone("krita", 300_000_000), gone("quazip-qt6", 1_000_000)],
            ..Plan::default()
        };
        (Wanted::Remove(Box::new(going)), plan)
    }

    const KEPT: [&str; 2] = [".config/kritarc", ".local/share/krita/brush"];

    #[test]
    fn the_card_of_a_removal_says_what_goes_and_where_data_stays() {
        let home = home(&KEPT);
        let (wanted, plan) = going(&home, false);
        let offer = offered(wanted, plan);
        assert_eq!(
            offer.titles(),
            ("Remove “Krita”".to_owned(), "krita".to_owned())
        );
        let told = told(&offer);
        assert!(told.iter().all(|(_, care)| !care), "{told:?}");
        let told: Vec<&str> = told.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(
            told,
            [
                "Removes krita 2-1, for everybody on this computer",
                "Removes 1 package more that only it needed: quazip-qt6",
                "Frees 301\u{a0}MB",
                "What is called like it in your home stays, likely its data and settings: less than \
                 1\u{a0}MB in ~/.config/kritarc, ~/.local/share/krita",
                "The system's settings for it, where they were changed, stay as files that end in \
                 .pacsave",
                "Asks for an administrator's password next. Once packages are being removed, it \
                 can't be stopped",
            ]
        );
    }

    #[test]
    fn what_may_be_unexpected_comes_first_and_no_package_is_left_out() {
        let home = home(&KEPT);
        let (wanted, mut plan) = going(&home, true);
        let Wanted::Remove(mut going) = wanted else {
            panic!("a removal");
        };
        going.unheard = true;
        going.also = vec!["Krita Brush ” Tool".into()];
        plan.uses = vec!["gimp".into()];
        let many = (0..3 * NAMED).map(|n| Removal {
            name: format!("lib{n}"),
            version: "1-1".into(),
            by: None,
            size: 1,
        });
        plan.removals.extend(many);
        let offer = offered(Wanted::Remove(going), plan);
        assert_eq!(offer.titles().0, "Remove “Krita”, its data to the trash");
        let told = told(&offer);
        let care: Vec<&str> = told
            .iter()
            .take_while(|(_, care)| *care)
            .map(|(t, _)| t.as_str())
            .collect();
        assert_eq!(
            care,
            [
                "Moves what is called like it in your home to the trash: less than 1\u{a0}MB in \
                 ~/.config/kritarc, ~/.local/share/krita",
                UNHEARD,
                "Removes “Krita Brush ' Tool” too, from the same package",
                "gimp can use what is removed, and will do without it",
            ]
        );
        assert!(told[care.len()..].iter().all(|(_, care)| !care));
        let all: Vec<&str> = told.iter().map(|(t, _)| t.as_str()).collect();
        let all = all.join("\n");
        for n in 0..3 * NAMED {
            assert!(all.contains(&format!("lib{n}")), "{n}");
        }
        assert!(all.contains("What it keeps elsewhere stays"), "{all}");
        assert!(all.contains("free only once you empty that"), "{all}");
    }

    #[test]
    fn data_that_isnt_found_isnt_said_to_go() {
        let empty = home(&["x"]);
        let (wanted, plan) = going(&empty, true);
        let offer = offered(wanted, plan);
        assert_eq!(offer.titles().0, "Remove “Krita”");
        let told = told(&offer);
        assert!(told.iter().all(|(_, care)| !care), "{told:?}");
        assert!(told[3].0.starts_with("No data or settings"), "{told:?}");
        assert_eq!(
            removed_said(&offer.result(&Applied::default())),
            "Removed Krita and 1 package only it needed; no data was found by its name"
        );
    }

    #[test]
    fn only_a_plan_that_removes_the_app_is_offered() {
        let home = home(&KEPT);
        let ask = |answer| {
            let fake = Fake::answering(vec![answer]);
            let end = offer(&fake, going(&home, true).0, QUIET, NEVER);
            let asked = fake.asked.lock().unwrap().clone();
            assert_eq!(asked, [Wish::Remove(vec!["krita".into()])]);
            end.unwrap_err()
        };
        let removal = || going(&home, true).1;
        for other in [
            plan(),
            Plan {
                remove: false,
                ..removal()
            },
            Plan {
                changes: plan().changes,
                ..removal()
            },
            Plan {
                removals: removal().removals.split_off(1),
                ..removal()
            },
        ] {
            let why = ask(planned(other)).why;
            assert_eq!(
                why,
                "org.kde.krita isn't removed: the service planned something else"
            );
        }
        // And a removal isn't taken for an install.
        let fake = Fake::answering(vec![planned(removal())]);
        assert!(offer(&fake, krita(), QUIET, NEVER).is_err());
        // The agent can do something about these.
        let why = ask(Ok(Answer::Failed(Failed::changed(
            "krita is running: close it first",
        ))));
        assert!(why.changed && why.why.contains("isn't removed: krita is running"));
        for file in KEPT {
            assert!(home.0.join(file).exists());
        }
    }

    #[test]
    fn data_goes_only_when_it_was_to_go_and_no_stop_came() {
        let end = |data: bool, stopped: bool| {
            let home = home(&KEPT);
            let (wanted, plan) = going(&home, data);
            let offer = offered(wanted, plan);
            let Wanted::Remove(going) = &offer.wanted else {
                panic!("a removal");
            };
            going.put_away(QUIET, &|| stopped);
            let trash = home.0.join(".local/share/Trash/files");
            assert_eq!(trash.join("krita/brush").exists(), data && !stopped);
            let there = KEPT.iter().filter(|f| home.0.join(f).exists()).count();
            let applied = Applied {
                pacsave: vec!["/etc/krita.conf.pacsave".into()],
                ..Applied::default()
            };
            (there, removed_said(&offer.result(&applied)))
        };
        let settings = ". The system's settings for it that were changed are kept in \
                        /etc/krita.conf.pacsave";
        let places = "~/.config/kritarc, ~/.local/share/krita";
        let (there, said) = end(true, false);
        assert_eq!(there, 0);
        assert_eq!(
            said,
            format!(
                "Removed Krita and 1 package only it needed. What is likely its data is in the \
                 trash, from {places}. Its space is free once you empty the trash{settings}"
            )
        );
        let (there, said) = end(false, false);
        assert_eq!(there, 2);
        assert_eq!(
            said,
            format!(
                "Removed Krita and 1 package only it needed; what is likely its data is still \
                 there, in {places}{settings}"
            )
        );
        let (there, said) = end(true, true);
        assert_eq!(there, 2);
        assert!(said.contains(&format!("isn't in the trash: {places} is still there")));
    }

    #[test]
    fn what_stays_in_any_case_is_told_with_why() {
        let home = home(&KEPT);
        let link = home.0.join(".cache");
        std::fs::create_dir(&link).unwrap();
        std::os::unix::fs::symlink(&home.0, link.join("krita")).unwrap();
        std::fs::create_dir(home.0.join(".local/share/Krita")).unwrap();
        let (wanted, plan) = going(&home, true);
        let offer = offered(wanted, plan);
        let told = told(&offer);
        for line in [
            "Moves what is called like it in your home to the trash: less than 1\u{a0}MB in \
             ~/.config/kritarc",
            "Leaves ~/.cache/krita: skyarch moves nothing behind a link or with another disk in it",
            "Leaves ~/.local/share/Krita, ~/.local/share/krita: other programs could have their \
             data there",
        ] {
            assert!(told.iter().any(|(t, _)| t == line), "{line}: {told:?}");
        }
        let Wanted::Remove(going) = &offer.wanted else {
            panic!("a removal");
        };
        going.put_away(QUIET, NEVER);
        let said = removed_said(&offer.result(&Applied::default()));
        assert!(
            said.contains(
                "is in the trash, from ~/.config/kritarc. Its space is free once you empty the \
                 trash. Left in place, as other programs could have data there: \
                 ~/.local/share/Krita, ~/.local/share/krita. Left in place, as it is behind a link \
                 or on another disk: ~/.cache/krita"
            ),
            "{said}"
        );
        assert!(home.0.join(".cache/krita/.config").exists());
        assert!(home.0.join(".local/share/krita/brush").exists());
        // The trash can't be used: nothing is deleted instead.
        std::fs::remove_dir_all(home.0.join(".local/share/Trash")).unwrap();
        std::fs::write(home.0.join(".local/share/Trash"), "").unwrap();
        std::fs::write(home.0.join(".config/kritarc"), "").unwrap();
        let going = self::going(&home, true).0;
        let Wanted::Remove(going) = going else {
            panic!("a removal");
        };
        going.put_away(QUIET, NEVER);
        assert_eq!(going.left(), "left");
        assert!(home.0.join(".config/kritarc").exists());
    }

    #[test]
    fn a_removal_says_that_it_removes() {
        let changing = Progress {
            stage: Stage::Changing,
            percent: 40,
        };
        assert_eq!(at(&changing, true), "Removing packages: 40%");
        assert_eq!(at(&changing, false), "Installing packages: 40%");
    }

    #[test]
    fn a_removal_that_breaks_off_says_how_to_finish_it() {
        let home = home(&KEPT);
        let (wanted, plan) = going(&home, true);
        let offer = offered(wanted, plan);
        let failed = Failed {
            broke_off: Some(Box::new(BrokeOff {
                done: vec!["krita".into()],
                not_done: vec!["quazip-qt6".into()],
                ..BrokeOff::default()
            })),
            ..Failed::new("disk error")
        };
        let fake = Fake::answering(vec![Ok(Answer::Failed(failed))]);
        let Err(Undone::Ended(Stopped { why, .. })) = carry_out(&fake, &offer, QUIET, NEVER) else {
            panic!("it failed");
        };
        assert!(why.contains("Finished: krita; not finished: quazip-qt6"));
        assert!(why.contains("`sudo pacman -Rs quazip-qt6`"), "{why}");
        assert!(!why.contains("-Syu"), "{why}");
    }
}
