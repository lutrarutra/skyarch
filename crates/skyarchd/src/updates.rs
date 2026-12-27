//! Updates: a look once a day at what is newer, and having all of it installed with one press in the settings.
//!
//! Nothing here installs in a way of its own. The system's packages, skyarch's among them, come through skyarch-pkgd as
//! for the agent's `upgrade` ([`crate::packages`]): its plan of a full upgrade is the look, made with lists in the
//! service's own folder, and carrying that plan out is the update, which has the person asked for an administrator's
//! password. The apps come through skyarch-flatpak, for this user alone.
//!
//! The daily look only looks. It waits for a network that costs nothing, does it seldom on battery, never wakes the
//! computer, and asks no one but those the packages and apps come from, and Arch for its news. Nothing about the person or
//! the computer is sent.
//!
//! What is left to do after an update (a restart, a new login, or putting right what broke off) isn't noted but found out
//! from what runs and from pacman's log ([`needs`], [`log`]), so it is right for a `pacman -Syu` in a terminal too. It is
//! told as soon as whatever program changed packages gives back pacman's lock.

mod hold;
mod log;
mod needs;

use std::fs;
use std::io::Read;
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use skyarch_hypr::Instance;
use skyarch_packages::client::Packages;
use skyarch_packages::job::{Event, Stage};
use skyarch_packages::plan::{self, Plan};
use skyarch_software::job::{self, Done, Job, Progress};
use skyarch_software::news;
use skyarch_software::worker::Flatpak;
use skyarch_system::logind::Manager;
use skyarch_system::network::{self, Way};
use skyarch_system::updates::{Anew, Busy, Ended, Found, Item, News, Part, State};

use crate::away::KeepsGoing;
use crate::llama::Heard;
use crate::packages::{self, Offer, Undone, Wanted};
use crate::saved::Saved;
use crate::settled::visible;
use crate::software::{Over, Store, Tell};
use hold::Holds;
use log::Log;
use needs::Computer;
use rustix::fs::inotify::{self, CreateFlags, WatchFlags};

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// How often it is seen whether a look is due. A computer that sleeps isn't woken for it.
const LOOK: Duration = Duration::from_secs(600);
/// How long one that failed is left alone.
const AGAIN: i64 = HOUR;
/// How old the last look is to be before the battery is used for one.
const ON_BATTERY: i64 = 3 * DAY;
/// How long a file from the web may take, and the most of Arch's news that is read.
const FETCHING: Duration = Duration::from_secs(15);
const MAX_NEWS: u64 = 1 << 20;
/// How many of the news are shown, and how old the oldest is where the last update isn't known.
const NEWS: usize = 5;
const NEWS_AGE: i64 = 30 * DAY;

const NO_NETWORK: &str = "There is no internet connection.";
const CHANGED: &str = "Something else would come with it now";

/// Who is told of every change.
pub type Told = Arc<dyn Fn(&State) + Send + Sync>;

/// What is kept from one look to the next.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    checked: Option<i64>,
    /// When it was last tried, with or without success.
    tried: Option<i64>,
    problem: String,
    found: Found,
    news: Vec<News>,
    holds: Holds,
    /// The last look was asked for.
    asked: bool,
    /// What an update left for the person to put right.
    trouble: Option<Trouble>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Trouble {
    at: i64,
    ok: bool,
    why: String,
}

/// What it is asked of and where; others in tests.
struct Around {
    packages: Option<Arc<dyn Packages>>,
    flatpak: Option<Arc<dyn Flatpak>>,
    /// What pacman has installed: a folder for each package.
    installed: Option<PathBuf>,
    log: PathBuf,
    /// This user's Flatpak apps.
    apps: Option<PathBuf>,
    kept: Option<PathBuf>,
    computer: Computer,
    now: fn() -> i64,
    way: fn() -> Way,
    on_battery: fn() -> bool,
    fetch: fn(&str, u64) -> Result<Vec<u8>, String>,
    /// Where the sign to wait is.
    hold: &'static str,
}

/// See the module.
pub struct Updates {
    around: Around,
    kept: Mutex<Kept>,
    going: Mutex<Option<Busy>>,
    ended: Mutex<Option<Ended>>,
    stop: AtomicBool,
    told: OnceLock<Told>,
    /// What they were told last.
    said: Mutex<Option<State>>,
}

impl std::fmt::Debug for Updates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Updates").finish_non_exhaustive()
    }
}

/// What a look gives.
#[derive(Default)]
struct Looked {
    offer: Option<Offer>,
    apps: job::Updates,
    found: Found,
    /// Why there is no knowing about the packages, and about the apps.
    packages_wrong: Option<String>,
    apps_wrong: Option<String>,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Updates {
    /// This computer's, in the session of `hyprland`.
    pub fn here(hyprland: &Instance) -> Arc<Updates> {
        let store = Store::here();
        let now = || jiff::Timestamp::now().as_second();
        let kept = crate::meter::state_dir().map(|dir| dir.join("updates.json"));
        Arc::new(Updates::with(Around {
            packages: store.packages().ok().cloned(),
            flatpak: store.flatpak().ok().cloned(),
            installed: store.places().pacman.clone(),
            log: log::FILE.into(),
            apps: store.places().flatpak.first().cloned(),
            kept,
            computer: Computer::here(hyprland.pid()),
            now,
            way: || {
                let bus = skyarch_system::Connection::system();
                bus.map_or(Way::None, |bus| network::way(&bus))
            },
            on_battery: || Manager::system().is_ok_and(|logind| logind.supply().on_battery),
            fetch,
            hold: hold::ADDRESS,
        }))
    }

    fn with(around: Around) -> Updates {
        let kept = around.kept.as_ref().and_then(|file| fs::read(file).ok());
        let kept = kept.and_then(|kept| serde_json::from_slice(&kept).ok());
        Updates {
            around,
            kept: Mutex::new(kept.unwrap_or_default()),
            going: Mutex::default(),
            ended: Mutex::default(),
            stop: AtomicBool::new(false),
            told: OnceLock::new(),
            said: Mutex::default(),
        }
    }

    /// Tells `told` of every change from now on, and looks once a day where the person hasn't turned that off.
    pub fn begin(self: &Arc<Self>, told: Told) {
        let _ = self.told.set(told);
        let this = Arc::downgrade(self);
        let started = thread::Builder::new()
            .name("updates".into())
            .spawn(move || {
                loop {
                    thread::sleep(LOOK);
                    let Some(this) = this.upgrade() else { return };
                    if this.is_due() && this.enter(false).is_ok() {
                        this.keep(|kept| kept.asked = false);
                        this.look_and_keep();
                    }
                    // Another program may have been ended while it changed packages, and left its lock.
                    this.tell_news();
                }
            });
        if let Err(e) = started {
            eprintln!("skyarchd: nothing looks for updates by itself: {e}");
        }
        let Some(folder) = self.around.installed.as_ref().and_then(|all| all.parent()) else {
            return;
        };
        let (this, folder) = (Arc::downgrade(self), folder.to_owned());
        let started = thread::Builder::new()
            .name("packages".into())
            .spawn(move || {
                let ended = each_lock(&folder, || match this.upgrade() {
                    Some(this) => {
                        this.tell_news();
                        true
                    }
                    None => false,
                });
                if let Err(e) = ended {
                    eprintln!("skyarchd: updates by other programs are seen later: {e}");
                }
            });
        if let Err(e) = started {
            eprintln!("skyarchd: updates by other programs are seen later: {e}");
        }
    }

    /// Tells of it if something is another than what was told last.
    fn tell_news(&self) {
        if lock(&self.said).as_ref() != Some(&self.state()) {
            self.tell();
        }
    }

    fn is_due(&self) -> bool {
        let (now, kept) = ((self.around.now)(), lock(&self.kept).clone());
        // The cheap questions first.
        is_daily()
            && due(now, &kept, false)
            && (self.around.way)() == Way::Open
            && (due(now, &kept, true) || !(self.around.on_battery)())
    }

    pub fn state(&self) -> State {
        let around = &self.around;
        let now = (around.now)();
        let log = Log::read(&around.log);
        let kept = lock(&self.kept).clone();
        let found = self.still(kept.found);
        let busy = lock(&self.going).clone();
        let changing = busy.as_ref().is_some_and(|busy| busy.installs)
            || around.computer.is_changing(&around.log, now);
        // Done with once packages were changed to the end since, or the computer came up again.
        let left = kept.trouble.is_some();
        let trouble = kept.trouble.filter(|trouble| {
            trouble.at >= around.computer.since() && log.completed.is_none_or(|at| at <= trouble.at)
        });
        let trouble = trouble.map(|trouble| Ended {
            ok: trouble.ok,
            why: trouble.why,
        });
        // What it was itself told by the service for packages says more than the log.
        let righted = left && trouble.is_none();
        let trouble = trouble.or_else(|| {
            let why = (!changing)
                .then(|| around.computer.unfinished(&log))
                .flatten()?;
            Some(Ended { ok: false, why })
        });
        // The computer may not come up again as it is.
        let (anew, anew_why) = match changing || trouble.is_some() {
            true => (Anew::Nothing, String::new()),
            false => around.computer.needs(&log, now),
        };
        let unfinished = trouble.is_some();
        let ended = lock(&self.ended).clone();
        let ended = ended
            .filter(|ended| !righted && !(unfinished && ended.ok && ended.why.is_empty()))
            .or(trouble);
        let hold = kept.holds.of(&found, std::env::consts::ARCH, now);
        let last = log.last();
        let since = last.as_ref().map_or(now - NEWS_AGE, |last| last.at);
        let mut news = kept.news;
        news.retain(|one| one.at > since);
        if found.system.items.is_empty() {
            news.clear();
        }
        State {
            daily: is_daily(),
            checked: kept.checked,
            problem: kept.problem,
            found,
            busy,
            ended,
            anew,
            anew_why,
            unfinished,
            changing,
            asked: kept.asked,
            last,
            hold,
            news,
        }
    }

    /// `found` without what was updated since, in a terminal or by the agent.
    fn still(&self, mut found: Found) -> Found {
        for part in [&mut found.skyarch, &mut found.system] {
            let is = |name: &str, version: &str| {
                let all = self.around.installed.as_ref();
                all.is_some_and(|all| all.join(format!("{name}-{version}")).is_dir())
            };
            part.items.retain(|item| match item.from.as_str() {
                "" => !is(&item.name, &item.to),
                from => is(&item.name, from),
            });
            if part.items.is_empty() {
                part.download = 0;
            }
        }
        if found.system.items.is_empty() && found.skyarch.items.is_empty() {
            found.goes.clear();
            found.held.clear();
            found.unsigned.clear();
        }
        let apps = self.around.apps.as_ref();
        found.apps.items.retain(|item| {
            // What comes along with the apps has no version here.
            item.from.is_empty()
                || apps.is_some_and(|apps| {
                    let active = fs::read_link(apps.join(&item.reference).join("active"));
                    active.is_ok_and(|active| active.as_os_str() == item.from.as_str())
                })
        });
        if found.apps.items.is_empty() {
            found.apps.download = 0;
        }
        found
    }

    fn tell(&self) {
        if let Some(told) = self.told.get() {
            let state = self.state();
            told(&state);
            *lock(&self.said) = Some(state);
        }
    }

    /// Takes the turn; an error if something is being done.
    fn enter(&self, installs: bool) -> Result<(), String> {
        {
            let mut going = lock(&self.going);
            if let Some(busy) = &*going {
                return Err(match busy.installs {
                    true => "Updates are being installed already".into(),
                    false => "It is looking for updates already".into(),
                });
            }
            self.stop.store(false, Ordering::Relaxed);
            *going = Some(Busy {
                installs,
                words: "Looking for updates".into(),
                percent: None,
                stops: true,
            });
        }
        *lock(&self.ended) = None;
        self.tell();
        Ok(())
    }

    fn leave(&self) {
        *lock(&self.going) = None;
        self.tell();
    }

    fn change(&self, change: impl FnOnce(&mut Busy)) -> bool {
        let changed = {
            let mut going = lock(&self.going);
            let Some(busy) = going.as_mut() else {
                return false;
            };
            let before = busy.clone();
            change(busy);
            *busy != before
        };
        if changed {
            self.tell();
        }
        changed
    }

    fn keep(&self, change: impl FnOnce(&mut Kept)) {
        let mut kept = lock(&self.kept);
        change(&mut kept);
        let Some(file) = &self.around.kept else {
            return;
        };
        let json = serde_json::to_vec(&*kept).unwrap_or_default();
        if let Err(e) = crate::software::keep(file, &json) {
            eprintln!("skyarchd: what there is to update isn't kept: {e}");
        }
    }

    /// Looks on a thread of its own: the person asks for it.
    pub fn check(self: &Arc<Self>) -> Result<(), String> {
        self.enter(false)?;
        self.keep(|kept| kept.asked = true);
        self.on_a_thread(Updates::look_and_keep)
    }

    /// Updates all of it, on a thread of its own.
    pub fn update(self: &Arc<Self>) -> Result<(), String> {
        self.enter(true)?;
        self.keep(|kept| kept.asked = true);
        self.on_a_thread(|this| {
            let ended = this.install();
            if let Some(ended) = &ended
                && !ended.ok
            {
                eprintln!("skyarchd: not all is updated: {}", ended.why);
            }
            *lock(&this.ended) = ended;
            this.leave();
        })
    }

    fn on_a_thread(self: &Arc<Self>, work: fn(&Updates)) -> Result<(), String> {
        let this = self.clone();
        let started = thread::Builder::new()
            .name("updates".into())
            .spawn(move || work(&this));
        started.map(drop).map_err(|e| {
            self.leave();
            e.to_string()
        })
    }

    /// Gives up what is being done, as far as it can be.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn set_daily(&self, on: bool) -> Result<(), String> {
        Saved::change(|saved| saved.daily_updates = (!on).then_some(false))
            .map_err(|e| e.to_string())?;
        self.tell();
        Ok(())
    }

    /// The word for the shell to ask whether to start anew what has to; none where nothing has to.
    pub fn asks(&self) -> Option<&'static str> {
        match self.state().anew {
            Anew::Nothing => None,
            Anew::Session => Some("skyarch-power log-out"),
            Anew::Computer => Some("skyarch-power restart"),
        }
    }

    fn over(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Has the turn, and gives it back.
    fn look_and_keep(&self) {
        let (over, says) = (
            || self.over(),
            |words: String| {
                self.change(|busy| busy.words.clone_from(&words));
            },
        );
        if (self.around.way)() == Way::None {
            self.keep(|kept| {
                kept.tried = Some((self.around.now)());
                kept.problem = NO_NETWORK.into();
            });
        } else {
            let looked = self.look(&says, &over);
            if !over() {
                self.keep_looked(&looked);
            }
        }
        self.leave();
    }

    /// Finds out what is newer.
    fn look(&self, says: Tell<'_>, over: Over<'_>) -> Looked {
        let mut looked = Looked::default();
        if let Some(service) = &self.around.packages {
            let heard = |event: &Event| self.heard(event);
            let service = Heard {
                service: service.as_ref(),
                heard: &heard,
            };
            match packages::offer(&service, Wanted::Upgrade, says, over) {
                Ok(offer) => {
                    if let Some(offer) = &offer {
                        looked.found = found_in(offer.plan());
                    }
                    looked.offer = offer;
                }
                Err(end) => {
                    let why = end.why.trim_start_matches("the system isn't upgraded: ");
                    looked.packages_wrong = Some(why.to_owned());
                }
            }
        }
        if let Some(flatpak) = self.around.flatpak.as_ref().filter(|_| !over()) {
            says("Looking for newer apps".into());
            self.change(|busy| busy.percent = None);
            match flatpak.run(&Job::Updates, &mut |_| {}, over) {
                Ok(Some(Done::Updates(updates))) => {
                    looked.found.apps = part_of(&updates);
                    looked.apps = updates;
                }
                Ok(None) => {}
                Ok(Some(_)) => looked.apps_wrong = Some("Flatpak did something else".into()),
                Err(failed) => looked.apps_wrong = Some(visible(&failed.why)),
            }
        }
        looked
    }

    /// Keeps what a look gave, with the news and the sign to wait that go with it.
    fn keep_looked(&self, looked: &Looked) {
        let fetch = self.around.fetch;
        let system = !looked.found.system.items.is_empty();
        let news = system.then(|| {
            let read = fetch(news::FEED, MAX_NEWS).and_then(|feed| news::read(&feed));
            read.map_err(|e| eprintln!("skyarchd: Arch's news can't be had: {e}"))
        });
        let holds = (system || !looked.found.skyarch.items.is_empty())
            .then_some(self.around.hold)
            .filter(|address| !address.is_empty())
            .and_then(|address| fetch(address, hold::MAX).ok());
        let holds = holds.map(|file| Holds::read(&file)).unwrap_or_default();
        let wrong: Vec<String> = [
            ("The system couldn't be looked at", &looked.packages_wrong),
            ("The apps couldn't be looked at", &looked.apps_wrong),
        ]
        .into_iter()
        .filter_map(|(what, why)| Some(format!("{what}: {}.", why.as_ref()?.trim_end_matches('.'))))
        .collect();
        for wrong in &wrong {
            eprintln!("skyarchd: {wrong}");
        }
        let now = (self.around.now)();
        self.keep(|kept| {
            kept.tried = Some(now);
            if wrong.is_empty() {
                kept.checked = Some(now);
            }
            kept.problem = wrong.join(" ");
            // What isn't known now is as it was.
            let before = std::mem::replace(&mut kept.found, looked.found.clone());
            if looked.packages_wrong.is_some() {
                kept.found = Found {
                    apps: std::mem::take(&mut kept.found.apps),
                    ..before.clone()
                };
            }
            if looked.apps_wrong.is_some() {
                kept.found.apps = before.apps;
            }
            match news {
                Some(Ok(items)) => kept.news = read_news(items),
                Some(Err(())) => {}
                None => kept.news.clear(),
            }
            kept.holds = holds;
        });
    }

    /// How far the service for packages is.
    fn heard(&self, event: &Event) {
        self.change(|busy| match event {
            Event::Progress(progress) => {
                let known = matches!(progress.stage, Stage::Fetching | Stage::Changing);
                busy.percent = known.then_some(progress.percent);
            }
            Event::Lists | Event::Changing => busy.stops = false,
            _ => {}
        });
    }

    /// Updates all of it. What is to say of it, if there is something.
    fn install(&self) -> Option<Ended> {
        let not = |why: String| Some(Ended { ok: false, why });
        if (self.around.way)() == Way::None {
            return not(NO_NETWORK.into());
        }
        // The person may leave meanwhile.
        let keeps = KeepsGoing::start("Updates are being installed");
        let over = || self.over();
        let says = |words: String| {
            if self.change(|busy| busy.words.clone_from(&words)) {
                keeps.gets_on();
            }
        };
        let shown = self.state();
        let looked = self.look(&says, &over);
        if over() {
            return None;
        }
        self.keep_looked(&looked);
        if let Some(why) = &looked.packages_wrong {
            return not(format!(
                "Nothing was updated: {}.",
                why.trim_end_matches('.')
            ));
        }
        if let Some(why) = beyond(&shown.found, &looked.found) {
            return not(format!(
                "Nothing was updated yet. {CHANGED}: {why}. Have a look, and press Update again."
            ));
        }
        if shown.hold.is_none() && self.state().hold.is_some() {
            return not("Nothing was updated yet, as there is a reason to wait now.".into());
        }

        let mut beside = None;
        if let (Some(offer), Some(service)) = (&looked.offer, &self.around.packages) {
            let heard = |event: &Event| {
                keeps.gets_on();
                self.heard(event);
            };
            let service = Heard {
                service: service.as_ref(),
                heard: &heard,
            };
            let trouble = |ok: bool, why: String| {
                let at = (self.around.now)();
                let why = visible(&why);
                self.keep(|kept| {
                    kept.trouble = Some(Trouble {
                        at,
                        ok,
                        why: why.clone(),
                    });
                });
                why
            };
            match packages::carry_out(&service, offer, &says, &over) {
                Ok(applied) => {
                    self.keep(|kept| {
                        kept.trouble = None;
                        kept.found = Found {
                            apps: std::mem::take(&mut kept.found.apps),
                            ..Found::default()
                        };
                    });
                    beside = offer.beside(&applied).map(|why| trouble(true, why));
                }
                Err(Undone::Stopped) => return None,
                Err(Undone::Declined(_)) => {
                    return not("Nothing was updated, as no password was given.".into());
                }
                Err(Undone::Changed { why, .. }) => {
                    return not(format!(
                        "Nothing was updated yet. {CHANGED}: {why}. Press Update again."
                    ));
                }
                Err(Undone::Failed(why)) => return not(offer.wanted.not_done(&why).why),
                Err(Undone::Ended(end)) => return not(trouble(false, end.why)),
            }
        }
        let apps = self.install_apps(&looked, &says, &over, &keeps);
        match (beside, apps) {
            (None, None) => Some(Ended {
                ok: true,
                why: String::new(),
            }),
            (Some(beside), None) => Some(Ended {
                ok: true,
                why: beside,
            }),
            (beside, Some(why)) => {
                let system = beside.unwrap_or_else(|| match looked.offer {
                    Some(_) => "The system is updated".into(),
                    None => String::new(),
                });
                let why = format!("{system}. The apps aren't: {why}.");
                not(why.trim_start_matches(". ").to_owned())
            }
        }
    }

    /// Updates the apps; why not, if so.
    fn install_apps(
        &self,
        looked: &Looked,
        says: Tell<'_>,
        over: Over<'_>,
        keeps: &KeepsGoing,
    ) -> Option<String> {
        let flatpak = self.around.flatpak.as_ref()?;
        if let Some(why) = &looked.apps_wrong {
            return Some(why.trim_end_matches('.').to_owned());
        }
        if looked.apps.is_empty() {
            return None;
        }
        says("Updating apps".into());
        self.change(|busy| (busy.stops, busy.percent) = (true, None));
        let mut progress = |progress: Progress| {
            keeps.gets_on();
            self.change(|busy| busy.percent = Some(progress.percent));
        };
        let updates = looked.apps.clone();
        match flatpak.run(&Job::Update { updates }, &mut progress, over) {
            Ok(Some(_)) => {
                self.keep(|kept| kept.found.apps = Part::default());
                None
            }
            Ok(None) => Some("you stopped it".into()),
            Err(failed) => Some(visible(failed.why.trim_end_matches('.'))),
        }
    }
}

fn is_daily() -> bool {
    Saved::load().daily_updates.unwrap_or(true)
}

/// Whether a look is due by the clock. A time in the future is of a clock that was wrong.
fn due(now: i64, kept: &Kept, on_battery: bool) -> bool {
    let past = |at: Option<i64>, age: i64| at.is_none_or(|at| at > now || now - at >= age);
    let age = match on_battery {
        true => ON_BATTERY,
        false => DAY,
    };
    past(kept.checked, age) && past(kept.tried, AGAIN)
}

/// Calls `then` whenever a program that changes packages begins or is done, by pacman's lock in `folder`, for as long as it
/// says true.
fn each_lock(folder: &Path, then: impl Fn() -> bool) -> rustix::io::Result<()> {
    let watch = inotify::init(CreateFlags::CLOEXEC)?;
    inotify::add_watch(&watch, folder, WatchFlags::CREATE | WatchFlags::DELETE)?;
    let mut space = [MaybeUninit::uninit(); 4096];
    let mut heard = inotify::Reader::new(&watch, &mut space);
    loop {
        let is = heard.next()?.file_name() == Some(c"db.lck");
        if is && !then() {
            return Ok(());
        }
    }
}

/// A plan's packages, as they are shown.
fn found_in(plan: &Plan) -> Found {
    let mut found = Found {
        goes: plan.removals.iter().map(|r| r.name.clone()).collect(),
        held: plan.held.iter().map(|h| h.name.clone()).collect(),
        unsigned: plan.unsigned.clone(),
        ..Found::default()
    };
    for change in &plan.changes {
        let package = &change.package;
        let part = match plan::is_own(&package.name) {
            true => &mut found.skyarch,
            false => &mut found.system,
        };
        part.items.push(Item {
            name: package.name.clone(),
            from: change.from.clone().unwrap_or_default(),
            to: package.version.clone(),
            ..Item::default()
        });
    }
    found.skyarch.download = plan.own_download;
    found.system.download = plan.download.saturating_sub(plan.own_download);
    found
}

fn part_of(updates: &job::Updates) -> Part {
    let apps = updates.apps.iter().map(|app| Item {
        name: visible(&app.name),
        from: app.from.clone(),
        to: String::new(),
        reference: app.reference.clone(),
        reaches: app.reaches.iter().map(|what| visible(what)).collect(),
    });
    let mut items: Vec<Item> = apps.collect();
    // Runtimes alone are something to update too, and else belong to the apps.
    if items.is_empty() && !updates.with.is_empty() {
        items.push(Item {
            name: "What the apps share".into(),
            ..Item::default()
        });
    }
    Part {
        items,
        download: updates.download,
    }
}

/// What of `now` the person hasn't seen in `shown` and has to know first, if anything: newer versions still are no
/// such thing.
fn beyond(shown: &Found, now: &Found) -> Option<String> {
    let new = |now: &[String], shown: &[String]| now.iter().find(|n| !shown.contains(n)).cloned();
    if let Some(name) = new(&now.goes, &shown.goes) {
        return Some(format!("{name} would be removed"));
    }
    if let Some(repo) = new(&now.unsigned, &shown.unsigned) {
        return Some(format!("packages of {repo} needn't be signed"));
    }
    now.apps.items.iter().find_map(|app| {
        let before = shown
            .apps
            .items
            .iter()
            .find(|a| a.reference == app.reference);
        let before = before.map_or(&[][..], |app| &app.reaches);
        let more = new(&app.reaches, before)?;
        Some(format!("{} may reach {more}", app.name))
    })
}

fn read_news(items: Vec<news::Item>) -> Vec<News> {
    let all = items.into_iter().filter_map(|item| {
        let at = jiff::fmt::rfc2822::parse(&item.published).ok()?;
        Some(News {
            title: visible(&item.title),
            link: item.link,
            at: at.timestamp().as_second(),
        })
    });
    all.take(NEWS).collect()
}

/// A small file from the web. Whoever has it learns no more than that skyarch asks.
fn fetch(address: &str, most: u64) -> Result<Vec<u8>, String> {
    let http: ureq::Agent = ureq::Agent::config_builder()
        .user_agent("skyarch")
        .https_only(true)
        .timeout_global(Some(FETCHING))
        .build()
        .into();
    let mut response = http.get(address).call().map_err(|e| e.to_string())?;
    let mut content = Vec::new();
    let body = response.body_mut().as_reader().take(most + 1);
    let read = { body }.read_to_end(&mut content);
    read.map_err(|e| e.to_string())?;
    match content.len() as u64 > most {
        true => Err("it is larger than it should be".into()),
        false => Ok(content),
    }
}

#[cfg(test)]
mod tests;
