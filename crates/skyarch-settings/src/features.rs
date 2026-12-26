//! The custom features: what a developer agent built into the person's own version of skyarch (docs/own-builds.md), which
//! of it is on, and having more built.
//!
//! A switch alone changes nothing yet: another version has to be built for it, so several are gathered first. The
//! official `skyarch own features` does the rest, on its own, also when this window is closed; the page follows it by
//! the files it writes.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk::prelude::*;
use gtk::{Align, Orientation, gio, glib};
use skyarch_own::Places;
use skyarch_own::features::{self, Clash, Feature, Look, Stands};
use skyarch_system::updates::{self, Updates};
use skyarch_ui::{self as ui, Row, Size, Toasts, Tone, Variant};

use crate::pieces::{Place, Rows, Switch, away, shows, tried};

const ICON: &str = "lucide-package-symbolic";
/// The shell's, which shows its card for a developer agent that changes skyarch itself.
const ACTION: &str = "change-skyarch";
/// Several files change at once.
const SETTLE: Duration = Duration::from_millis(150);
/// How often it is looked how far a build is.
const LOOK: Duration = Duration::from_secs(10);

/// The page. Keep it for as long as it's shown.
pub struct FeaturesPage {
    place: Place,
    toasts: Toasts,
    empty: gtk::Box,
    /// What there is to know, and to do about it.
    notices: Rows<Notice>,
    /// Without what a switch changes, so that this keeps the keyboard.
    rows: Rows<Feature>,
    /// What says that, by the feature's name.
    parts: RefCell<HashMap<String, Parts>>,
    new: gtk::Button,
    /// What there is to know once there is one.
    about: gtk::Box,
    /// What the person switched and hasn't applied.
    switched: RefCell<Vec<(String, bool)>>,
    /// It is being done, from here.
    applying: Cell<bool>,
    watched: RefCell<Vec<gio::FileMonitor>>,
    /// It is read anew soon.
    soon: Cell<bool>,
    /// And after a while, as a build goes on.
    later: Cell<bool>,
    /// Counts the times it was read: only the latest is shown.
    read: Cell<u64>,
}

impl std::fmt::Debug for FeaturesPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeaturesPage").finish_non_exhaustive()
    }
}

/// What of a row changes with its switch.
struct Parts {
    /// With a badge in it.
    state: gtk::Box,
    switch: Option<Switch>,
}

/// A sentence under the list, with what can be done.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Notice {
    words: String,
    tone: Tone,
    does: Option<Does>,
    /// The switches can be put back.
    undo: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    /// Uses the version with what is on, in these words.
    Apply(&'static str),
    /// Opens the card for a developer agent.
    BringOver,
    /// Has the shell ask whether to log out, as the power menu does.
    LogOut,
}

impl FeaturesPage {
    pub fn new(toasts: &Toasts) -> Rc<FeaturesPage> {
        let page = gtk::Box::new(Orientation::Vertical, 12);
        page.append(&ui::muted(
            "What a developer agent built for you. It is in a version of your own, beside the official one.",
        ));
        let empty = ui::nothing(
            ICON,
            "Nothing yet. Say what you miss in skyarch, and a developer agent builds it for you.",
        );
        page.append(&empty);
        let rows = Rows::new();
        page.append(rows.list());
        // Under the list: a switch stays where it is as they come and go.
        let notices = Rows::of(gtk::Box::new(Orientation::Vertical, 8));
        page.append(notices.list());
        let new = ui::button_with_icon("lucide-plus-symbolic", "Have one built", Variant::Solid);
        new.set_halign(Align::Start);
        ui::speak(&new, "Have a developer agent build a feature");
        page.append(&new);
        let about = ui::notice(
            "What you switch off is kept, also when skyarch is updated. To be rid of something for good, or to have it \
             changed, tell a developer agent in the same way.",
            Tone::Plain,
        );
        page.append(&about);
        let this = Rc::new(FeaturesPage {
            place: Place::new(&page),
            toasts: toasts.clone(),
            empty,
            notices,
            rows,
            parts: RefCell::default(),
            new,
            about,
            switched: RefCell::default(),
            applying: Cell::new(false),
            watched: RefCell::default(),
            soon: Cell::new(false),
            later: Cell::new(false),
            read: Cell::new(0),
        });
        let toasts = toasts.clone();
        this.new.connect_clicked(move |_| shows(ACTION, &toasts));
        // It may have been changed meanwhile where no file tells.
        let seen = Rc::downgrade(&this);
        this.root().connect_map(move |_| {
            if let Some(this) = seen.upgrade() {
                this.read();
            }
        });
        this.read();
        this
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    fn read(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        let switched = self.switched.borrow().clone();
        let count = self.read.get() + 1;
        self.read.set(count);
        glib::spawn_future_local(async move {
            let look = away(move || {
                let places = Places::user().ok_or("your home folder isn't known")?;
                features::look(&places, &switched)
            });
            let look = look.await;
            let (Some(this), Some(look)) = (this.upgrade(), look) else {
                return;
            };
            if this.read.get() != count {
                return;
            }
            this.watch();
            match look {
                Ok(look) => this.show(&look),
                Err(why) => {
                    let words = format!("Your features can't be read: {}", sentence(&why));
                    this.place.show_missing(ICON, &words);
                }
            }
        });
    }

    /// Watches the files that say how things stand, as far as they are there.
    fn watch(self: &Rc<Self>) {
        let Some(places) = Places::user().filter(|_| self.watched.borrow().len() < 2) else {
            return;
        };
        let folders = [
            places.own.clone(),
            // Its changes, by the branch they are on.
            places.source().join(".git/refs/heads"),
        ];
        let watched = folders.iter().filter(|folder| folder.is_dir());
        let watched = watched.filter_map(|folder| {
            let monitor = gio::File::for_path(folder)
                .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
                .ok()?;
            let this = Rc::downgrade(self);
            monitor.connect_changed(move |_, _, _, _| {
                if let Some(this) = this.upgrade() {
                    this.read_soon();
                }
            });
            Some(monitor)
        });
        let watched = watched.collect();
        for old in self.watched.replace(watched) {
            old.cancel();
        }
    }

    fn read_soon(self: &Rc<Self>) {
        if self.soon.replace(true) {
            return;
        }
        let this = Rc::downgrade(self);
        glib::timeout_add_local_once(SETTLE, move || {
            if let Some(this) = this.upgrade() {
                this.soon.set(false);
                this.read();
            }
        });
    }

    fn show(self: &Rc<Self>, look: &Look) {
        self.place.show_page();
        self.empty.set_visible(look.features.is_empty());
        self.rows.list().set_visible(!look.features.is_empty());
        self.about.set_visible(!look.features.is_empty());
        let changed = !self.switched.borrow().is_empty();
        let notices = notices(look, changed, self.applying.get(), SystemTime::now());
        let main = notices.iter().any(|notice| notice.does.is_some());
        self.notices.list().set_visible(!notices.is_empty());
        self.notices
            .show(notices, |notice| self.notice(notice).upcast());
        // Only one thing at a time is the one to do.
        let variant = match main {
            true => Variant::Outline,
            false => Variant::Solid,
        };
        ui::dress(&self.new, variant, Size::Medium);
        self.show_rows(look);
        let goes_on = look.building.is_some() || self.applying.get();
        if goes_on && self.root().is_mapped() && !self.later.replace(true) {
            let this = Rc::downgrade(self);
            glib::timeout_add_local_once(LOOK, move || {
                if let Some(this) = this.upgrade() {
                    this.later.set(false);
                    this.read();
                }
            });
        }
    }

    fn show_rows(self: &Rc<Self>, look: &Look) {
        let still = look.building.is_some()
            || self.applying.get()
            || matches!(look.stands, Stands::Updated | Stands::NoSource);
        let shown = look.features.iter().map(|feature| Feature {
            on: false,
            runs: false,
            building: false,
            ..feature.clone()
        });
        self.rows
            .show(shown.collect(), |feature| self.row(feature).upcast());
        let mut parts = self.parts.borrow_mut();
        parts.retain(|name, _| look.features.iter().any(|f| f.name == *name));
        for feature in &look.features {
            let Some(parts) = parts.get(&feature.name) else {
                continue;
            };
            let (words, tone) = state(feature, &look.stands);
            let said = parts.state.first_child().and_downcast::<gtk::Label>();
            if said.is_none_or(|said| said.text() != words) {
                ui::clear(&parts.state);
                parts.state.append(&ui::badge(words, tone));
            }
            if let Some(switch) = &parts.switch {
                switch.show(feature.on);
                switch.widget().set_sensitive(!still);
            }
        }
    }

    fn row(self: &Rc<Self>, feature: &Feature) -> gtk::Box {
        let state = gtk::Box::new(Orientation::Horizontal, 0);
        let mut row = Row::new(&feature.name, &detail(feature))
            .with_icon(ICON)
            .with(&state);
        let switch = (!feature.fixed).then(|| {
            let (this, name) = (Rc::downgrade(self), feature.name.clone());
            Switch::new(move |on| {
                if let Some(this) = this.upgrade() {
                    this.switch(&name, on);
                }
            })
        });
        if let Some(switch) = &switch {
            row = row.with(switch.widget());
        }
        let parts = Parts { state, switch };
        self.parts.borrow_mut().insert(feature.name.clone(), parts);
        row.root().clone()
    }

    fn notice(self: &Rc<Self>, notice: &Notice) -> gtk::Box {
        let shown = ui::notice(&notice.words, notice.tone);
        let button = |text: &str, variant, act: fn(&Rc<FeaturesPage>)| {
            let button = ui::button(text, variant);
            button.set_valign(Align::Center);
            let this = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    act(&this);
                }
            });
            shown.append(&button);
        };
        if notice.undo {
            button("Undo", Variant::Ghost, |this| {
                this.switched.take();
                this.read();
            });
        }
        match notice.does {
            Some(Does::Apply(words)) => button(words, Variant::Solid, FeaturesPage::apply),
            Some(Does::BringOver) => button("Bring them over", Variant::Solid, |this| {
                shows(ACTION, &this.toasts);
            }),
            Some(Does::LogOut) => button("Log out…", Variant::Solid, |this| {
                let asked = tried(this.toasts.clone(), || updates::Daemon.log_out());
                glib::spawn_future_local(async move {
                    asked.await;
                });
            }),
            None => {}
        }
        shown
    }

    /// The person moved a switch. Back where it was it counts for nothing.
    fn switch(self: &Rc<Self>, name: &str, on: bool) {
        let mut switched = self.switched.borrow_mut();
        let before = switched.len();
        switched.retain(|(one, _)| one != name);
        if switched.len() == before {
            switched.push((name.to_owned(), on));
        }
        drop(switched);
        self.read();
    }

    fn apply(self: &Rc<Self>) {
        if self.applying.replace(true) {
            return;
        }
        let switched = self.switched.borrow().clone();
        self.read();
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let done = away(move || apply(&switched)).await;
            let Some(this) = this.upgrade() else { return };
            this.applying.set(false);
            // Done or not, they show what is so.
            this.switched.take();
            if let Some(Err(why)) = done {
                // What the page itself says from now on needs no toast.
                let noted = away(|| Some(features::look(&Places::user()?, &[]).ok()?.failed));
                if noted.await.flatten().flatten().is_none() {
                    this.toasts.show(&sentence(&why), Tone::Warning);
                }
            }
            this.read();
        });
    }
}

/// Has the official `skyarch` do it, in a group of its own: closing the window doesn't end it. What it says, and
/// cargo, goes to a file, whose last line is why it didn't work.
fn apply(switched: &[(String, bool)]) -> Result<(), String> {
    let places = Places::user().ok_or("your home folder isn't known")?;
    let log = places.own.join("build.log");
    let failed = |e: io::Error| format!("it couldn't be started: {e}");
    let out = File::create(&log).map_err(failed)?;
    let mut skyarch = Command::new("/usr/bin/skyarch");
    skyarch.args(arguments(switched));
    let status = skyarch
        .stdin(Stdio::null())
        .stdout(out.try_clone().map_err(failed)?)
        .stderr(out)
        .process_group(0)
        .status()
        .map_err(failed)?;
    if status.success() {
        return Ok(());
    }
    let said = fs::read_to_string(&log).unwrap_or_default();
    let last = said.lines().last().unwrap_or("it didn't work");
    Err(last.trim_start_matches("skyarch: ").to_owned())
}

fn arguments(switched: &[(String, bool)]) -> Vec<String> {
    let switches = switched.iter().map(|(name, on)| match on {
        true => format!("--on={name}"),
        false => format!("--off={name}"),
    });
    let first = ["own", "features", "--apply"].map(str::to_owned);
    first.into_iter().chain(switches).collect()
}

/// `why` as a sentence.
fn sentence(why: &str) -> String {
    let mut letters = why.trim().chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    let rest = letters.as_str().trim_end_matches('.');
    format!("{}{rest}.", first.unwrap_or_default())
}

/// What it does, and what of the person's safety it changes.
fn detail(feature: &Feature) -> String {
    match feature.guards.is_empty() {
        true => feature.what.clone(),
        false => format!(
            "{}\nCareful: it changes {}.",
            feature.what,
            feature.guards.join(", ")
        ),
    }
}

/// Where a feature is, in a word or two.
fn state(feature: &Feature, stands: &Stands) -> (&'static str, Tone) {
    match feature {
        f if f.fixed && f.set_aside => ("Doesn't fit this skyarch", Tone::Warning),
        f if f.runs && f.on => ("In use", Tone::Good),
        f if f.runs => ("Still in use", Tone::Plain),
        f if f.building => ("Being built", Tone::Accent),
        f if !f.on => ("Off", Tone::Plain),
        _ if *stands == Stands::AfterLogin => ("From the next login", Tone::Plain),
        _ => ("Not in use yet", Tone::Plain),
    }
}

/// What there is to say under the list; `changed`: switches were moved, `applying`: from here.
fn notices(look: &Look, changed: bool, applying: bool, now: SystemTime) -> Vec<Notice> {
    let says = |words: String, tone| Notice {
        words,
        tone,
        does: None,
        undo: false,
    };
    let mut all = Vec::new();
    if let Some(since) = look.building {
        let minutes = now.duration_since(since).unwrap_or_default().as_secs() / 60;
        let since = match minutes {
            0 => "It has just begun.".to_owned(),
            1 => "It began a minute ago.".to_owned(),
            n => format!("It began {n} minutes ago."),
        };
        all.push(says(
            format!(
                "Your version is being built, which takes a few minutes. {since} You can go on working, and close this \
                 window."
            ),
            Tone::Accent,
        ));
    } else if applying {
        let words = match look.stands {
            Stands::ToBuild => "Your version is being made ready.",
            _ => "skyarch asks you before it uses your version: answer the card on your screen.",
        };
        all.push(says(words.into(), Tone::Accent));
    } else {
        // Of no use once they try something else.
        if let Some(why) = look.failed.as_ref().filter(|_| !changed) {
            let words = format!("{} Nothing has changed.", sentence(why));
            all.push(says(words, Tone::Bad));
        }
        all.extend(to_do(look, changed));
    }
    if look.unfinished {
        all.push(says(
            "A change is still being worked on. It is in no version yet, and stays as it is."
                .into(),
            Tone::Plain,
        ));
    }
    all
}

/// What the person can do for what is on to be what they use; nothing if it is.
fn to_do(look: &Look, changed: bool) -> Option<Notice> {
    let (words, tone, does) = match &look.stands {
        Stands::InUse => return None,
        Stands::AfterLogin => (
            "Your version starts when you log in again.".to_owned(),
            Tone::Accent,
            Some(Does::LogOut),
        ),
        Stands::Ready => {
            let words = match (&look.went_back, changed) {
                (Some(why), _) => format!("This version didn't work the last time: {why}."),
                (None, true) => "This version is there already, from before.".to_owned(),
                (None, false) => "Your version is ready, but not in use.".to_owned(),
            };
            (words, Tone::Plain, Some(Does::Apply("Use it")))
        }
        Stands::ToBuild => (
            "Your version has to be built first, which takes a few minutes. You are asked before it is used."
                .to_owned(),
            Tone::Plain,
            Some(Does::Apply("Build it")),
        ),
        Stands::Official => (
            "With everything off you use the official version.".to_owned(),
            Tone::Plain,
            Some(Does::Apply("Use it")),
        ),
        Stands::Clash(clash) => (clashes(clash), Tone::Warning, None),
        Stands::Updated => (
            "skyarch was updated, and your features aren't in the new version yet. A developer agent can bring them over."
                .to_owned(),
            Tone::Warning,
            Some(Does::BringOver),
        ),
        Stands::NoSource => (
            "What your version was built from isn't there any more, so nothing can be switched here."
                .to_owned(),
            Tone::Warning,
            None,
        ),
    };
    Some(Notice {
        words,
        tone,
        does,
        undo: changed && !matches!(look.stands, Stands::Updated | Stands::NoSource),
    })
}

fn clashes(clash: &Clash) -> String {
    let also = features::quoted(std::slice::from_ref(&clash.feature));
    format!(
        "{}. Switch {also} off too, or {} on.",
        clash.words(),
        features::quoted(&clash.needs)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(stands: Stands) -> Look {
        Look {
            features: Vec::new(),
            stands,
            building: None,
            failed: None,
            went_back: None,
            unfinished: false,
        }
    }

    #[test]
    fn a_row_says_where_its_feature_is() {
        let says = |on, runs, building| {
            let feature = Feature {
                on,
                runs,
                building,
                ..Feature::default()
            };
            state(&feature, &Stands::ToBuild).0
        };
        assert_eq!(says(true, true, false), "In use");
        assert_eq!(says(false, true, false), "Still in use");
        assert_eq!(says(true, false, true), "Being built");
        assert_eq!(says(true, false, false), "Not in use yet");
        assert_eq!(says(false, false, false), "Off");
        let careful = Feature {
            what: "It asks less.".into(),
            guards: vec!["what skyarch asks you for".into()],
            ..Feature::default()
        };
        let words = "It asks less.\nCareful: it changes what skyarch asks you for.";
        assert_eq!(detail(&careful), words);
    }

    #[test]
    fn it_offers_one_thing_to_do() {
        let now = SystemTime::now();
        let says = |look: &Look, changed| notices(look, changed, false, now);
        assert!(says(&look(Stands::InUse), false).is_empty());
        let waits = says(&look(Stands::AfterLogin), false);
        assert_eq!(waits[0].does, Some(Does::LogOut));
        let ready = says(&look(Stands::Ready), false);
        assert_eq!(ready[0].does, Some(Does::Apply("Use it")));
        assert!(!ready[0].undo && says(&look(Stands::Ready), true)[0].undo);
        let clash = Clash {
            feature: "B".into(),
            needs: vec!["A".into()],
        };
        let clash = &says(&look(Stands::Clash(clash)), true)[0];
        assert!(clash.does.is_none() && clash.undo);
        assert_eq!(
            clash.words,
            "“B” builds on “A”, so it can't be used without it. Switch “B” off too, or “A” on."
        );
        let mut building = look(Stands::ToBuild);
        building.building = Some(now - Duration::from_secs(190));
        let all = says(&building, true);
        assert!(all.len() == 1 && all[0].does.is_none());
        assert!(all[0].words.contains("3 minutes ago"));
        let mut failed = look(Stands::ToBuild);
        failed.failed = Some("it can't be built".into());
        let words = &says(&failed, false)[0].words;
        assert_eq!(words, "It can't be built. Nothing has changed.");
        assert_eq!(says(&failed, true).len(), 1);
    }

    #[test]
    fn names_go_along_whole() {
        let switched = [
            ("The clock: weeks".to_owned(), true),
            ("-x".to_owned(), false),
        ];
        let words = [
            "own",
            "features",
            "--apply",
            "--on=The clock: weeks",
            "--off=-x",
        ];
        assert_eq!(arguments(&switched), words);
    }
}
