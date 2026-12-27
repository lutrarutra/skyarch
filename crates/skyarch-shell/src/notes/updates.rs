//! What skyarch tells the person of updates, among the notifications: that there are some, and what is left to do after
//! one. skyarch's daemon finds both out ([`skyarch_system::updates`]), as for the page Updates; nothing is looked for here.
//!
//! - **There are updates:** once for the same ones and at most once a day, when the daily look found them. Whoever looked in
//!   the settings has seen them there.
//! - **After an update:** restart, sign out, or that it didn't finish, one of them. "Later" puts the card away, and a day
//!   later it comes back if it is still so. The buttons only bring up the power menu's own question.
//!
//! Between that, each waits behind the bell for as long as it is true, also after the shell was started anew: what was told
//! when is kept in a file. While packages are being changed, all stays as it was.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use serde::{Deserialize, Serialize};
use skyarch_apps::usage::Usage;
use skyarch_system::updates::{Anew, Daemon, Item, State, Updates};

use super::{Act, Notes, Own};
use crate::power::{Ask, Power, in_the_background};
use crate::tasks;

const WAITING: &str = "updates";
const AFTER: &str = "after-update";
const DAY: i64 = 24 * 3600;
/// How often it is seen whether something is to come back.
const LOOK: Duration = Duration::from_secs(1800);

/// What was told, and when, in seconds since 1970.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Told {
    /// The updates that the person knows of.
    waiting: Vec<String>,
    waiting_at: Option<i64>,
    /// There is a message of them.
    waits: bool,
    after: Option<(After, i64)>,
}

/// What is left to do after an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum After {
    Restart,
    SignOut,
    /// It didn't finish: no restart.
    Unfinished,
}

/// What becomes of a message.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Then {
    /// It comes up, also if it did before.
    Say(Words),
    /// It is behind the bell.
    Keep(Words),
    /// Nothing changes.
    Leave,
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Words {
    title: String,
    text: String,
}

impl Told {
    /// What of `state` to say of updates that wait.
    fn waiting(&mut self, state: &State, now: i64) -> Then {
        let found = &state.found;
        if found.is_empty() {
            self.waiting.clear();
            self.waits = false;
            return Then::Gone;
        }
        // It is better to wait, or something else comes first: what is told stays behind the bell.
        let holds = state.hold.is_some() || state.unfinished;
        let parts = [&found.skyarch, &found.system, &found.apps];
        let all: Vec<String> = parts
            .iter()
            .flat_map(|part| &part.items)
            .map(name)
            .collect();
        let is_new = all.iter().any(|one| !self.waiting.contains(one));
        if is_new && !holds && !state.asked && over(self.waiting_at, now) {
            self.waiting = all;
            self.waiting_at = Some(now);
            self.waits = true;
            return Then::Say(waiting(state));
        }
        if state.asked {
            self.waiting = all;
        }
        match self.waits && !holds {
            true => Then::Keep(waiting(state)),
            false => Then::Leave,
        }
    }

    /// What of `state` to say of the last update.
    fn after(&mut self, state: &State, now: i64) -> Then {
        let what = match state.anew {
            _ if state.unfinished => After::Unfinished,
            Anew::Computer => After::Restart,
            Anew::Session => After::SignOut,
            Anew::Nothing => {
                self.after = None;
                return Then::Gone;
            }
        };
        let words = after(what, state);
        match self.after {
            Some((before, at)) if before == what && !over(Some(at), now) => Then::Keep(words),
            _ => {
                self.after = Some((what, now));
                Then::Say(words)
            }
        }
    }
}

/// Whether a day has passed since `at`. One in the future is of a clock that was wrong.
fn over(at: Option<i64>, now: i64) -> bool {
    at.is_none_or(|at| at > now || now - at >= DAY)
}

/// One update, apart from an earlier one of the same package. An app has no version here but what it is updated from.
fn name(item: &Item) -> String {
    match item.reference.as_str() {
        "" => format!("{} {}", item.name, item.to),
        reference => format!("{reference} {}", item.from),
    }
}

fn waiting(state: &State) -> Words {
    let found = &state.found;
    let title = match found.count() {
        1 => "1 update is waiting".to_owned(),
        count => format!("{count} updates are waiting"),
    };
    let own = found.skyarch.items.len();
    let of = match own {
        0 => "",
        _ if own == found.count() => "It is a new version of skyarch. ",
        _ => "A new version of skyarch is among them. ",
    };
    let text = format!("{of}Nothing is installed before you say so.");
    Words { title, text }
}

fn after(what: After, state: &State) -> Words {
    let (title, text) = match what {
        After::Restart => ("Restart to finish the update", state.anew_why.as_str()),
        After::SignOut => ("Sign out to finish the update", state.anew_why.as_str()),
        After::Unfinished => (
            "The update didn't finish",
            "Don't restart the computer yet. Under Updates it says what to do.",
        ),
    };
    Words {
        title: title.into(),
        text: text.into(),
    }
}

/// Tells of updates from now on.
pub fn start(notes: &Rc<Notes>, power: &Rc<Power>) {
    // Beside what is kept of the apps.
    let file = Usage::path().map(|usage| usage.with_file_name("updates-told.json"));
    let told = file.as_ref().and_then(|file| fs::read(file).ok());
    let told = told.and_then(|told| serde_json::from_slice(&told).ok());
    let teller = Rc::new(Teller {
        notes: notes.clone(),
        power: power.clone(),
        told: RefCell::new(told.unwrap_or_default()),
        file,
        state: RefCell::default(),
    });
    let looks = teller.clone();
    glib::timeout_add_local(LOOK, move || {
        looks.look();
        glib::ControlFlow::Continue
    });
    in_the_background(
        || Daemon.follow(),
        move |heard| {
            let Ok(heard) = heard else { return };
            glib::spawn_future_local(async move {
                while let Ok(state) = heard.recv().await {
                    // While the daemon is away it is as it was.
                    if let Some(state) = state {
                        teller.state.replace(Some(state));
                        teller.look();
                    }
                }
            });
        },
    );
}

struct Teller {
    notes: Rc<Notes>,
    power: Rc<Power>,
    told: RefCell<Told>,
    file: Option<PathBuf>,
    state: RefCell<Option<State>>,
}

impl Teller {
    fn look(&self) {
        let state = self.state.borrow();
        let Some(state) = state.as_ref().filter(|state| !state.changing) else {
            return;
        };
        // The look that is going on may find others.
        if state.busy.is_some() {
            return;
        }
        let now = glib::real_time() / 1_000_000;
        let before = self.told.borrow().clone();
        let mut told = before.clone();
        self.does(WAITING, told.waiting(state, now), || vec![self.shows()]);
        let after = told.after(state, now);
        let what = told.after.map(|(what, _)| what);
        self.does(AFTER, after, || {
            vec![match what {
                Some(After::Restart) => self.asks("Restart…", Ask::Restart),
                Some(After::SignOut) => self.asks("Sign out…", Ask::LogOut),
                _ => self.shows(),
            }]
        });
        if told != before {
            self.keep(&told);
            self.told.replace(told);
        }
    }

    fn does(&self, key: &'static str, then: Then, buttons: impl Fn() -> Vec<Act>) {
        let own = |words: Words| {
            let mut buttons = buttons();
            buttons.push(Act::new("Later", || ()).stays());
            Own {
                key,
                title: words.title,
                text: words.text,
                buttons,
            }
        };
        match then {
            Then::Say(words) => {
                // The very same wouldn't come up again.
                self.notes.take_back(key);
                self.notes.put(own(words));
            }
            Then::Keep(words) => self.notes.put_behind(own(words)),
            Then::Leave => {}
            Then::Gone => self.notes.take_back(key),
        }
    }

    fn shows(&self) -> Act {
        Act::new("Show updates", || tasks::open_settings("updates")).stays()
    }

    /// It stays until it is done: they may say no to the question.
    fn asks(&self, label: &str, ask: Ask) -> Act {
        let (power, notes) = (self.power.clone(), Rc::downgrade(&self.notes));
        let does = move || {
            let monitor = notes.upgrade().and_then(|notes| notes.monitor());
            power.asked(ask, monitor.as_ref());
        };
        Act::new(label, does).stays()
    }

    fn keep(&self, told: &Told) {
        let Some(file) = &self.file else { return };
        let json = serde_json::to_vec(told).unwrap_or_default();
        let partial = file.with_extension("partial");
        let kept = file
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&partial, json))
            .and_then(|()| fs::rename(&partial, file));
        if let Err(e) = kept {
            eprintln!("skyarch-shell: what was told of updates isn't kept: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use skyarch_system::updates::{Found, Hold, Part};

    use super::*;

    const NOW: i64 = 1_798_200_000;

    fn state(skyarch: &[&str], system: &[&str]) -> State {
        let part = |names: &[&str]| Part {
            items: names
                .iter()
                .map(|name| Item {
                    name: (*name).into(),
                    to: "2-1".into(),
                    ..Item::default()
                })
                .collect(),
            download: 1,
        };
        State {
            found: Found {
                skyarch: part(skyarch),
                system: part(system),
                ..Found::default()
            },
            ..State::default()
        }
    }

    fn after(anew: Anew) -> State {
        State {
            anew,
            anew_why: "Why.".into(),
            ..State::default()
        }
    }

    fn title(then: &Then) -> (&str, bool) {
        match then {
            Then::Say(words) => (&words.title, true),
            Then::Keep(words) => (&words.title, false),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn updates_are_told_once_and_at_most_once_a_day() {
        let mut told = Told::default();
        assert_eq!(told.waiting(&State::default(), NOW), Then::Gone);
        let one = state(&[], &["vlc"]);
        let first = told.waiting(&one, NOW);
        assert_eq!(title(&first), ("1 update is waiting", true));
        // The same ones never again, however old; others after a day.
        assert!(!title(&told.waiting(&one, NOW + 9 * DAY)).1);
        let two = state(&["skyarch-git"], &["vlc"]);
        told.waiting_at = Some(NOW);
        let soon = told.waiting(&two, NOW + DAY - 1);
        assert_eq!(title(&soon), ("2 updates are waiting", false));
        let next = told.waiting(&two, NOW + DAY);
        assert_eq!(title(&next), ("2 updates are waiting", true));
        let Then::Say(words) = next else { panic!() };
        assert!(words.text.starts_with("A new version of skyarch is among"));
        // A shell that started since goes by the file.
        let json = serde_json::to_vec(&told).unwrap();
        let mut again: Told = serde_json::from_slice(&json).unwrap();
        assert!(!title(&again.waiting(&two, NOW + DAY + 60)).1);
        // They are installed.
        assert_eq!(again.waiting(&State::default(), NOW + DAY + 90), Then::Gone);
    }

    #[test]
    fn who_looked_knows_and_what_is_better_waited_for_isnt_told() {
        let mut told = Told::default();
        let asked = State {
            asked: true,
            ..state(&[], &["vlc"])
        };
        assert_eq!(told.waiting(&asked, NOW), Then::Leave);
        assert_eq!(told.waiting(&state(&[], &["vlc"]), NOW), Then::Leave);
        let held = State {
            hold: Some(Hold::default()),
            ..state(&[], &["mesa"])
        };
        assert_eq!(told.waiting(&held, NOW), Then::Leave);
        assert!(title(&told.waiting(&state(&[], &["mesa"]), NOW)).1);
        // They know of what they saw in the settings since: only the message says so.
        let more = State {
            asked: true,
            ..state(&[], &["mesa", "zlib"])
        };
        assert!(!title(&told.waiting(&more, NOW + DAY)).1);
    }

    #[test]
    fn what_is_left_to_do_comes_back_once_a_day_until_it_is_done() {
        let mut told = Told::default();
        let restart = after(Anew::Computer);
        assert_eq!(
            title(&told.after(&restart, NOW)),
            ("Restart to finish the update", true)
        );
        assert!(!title(&told.after(&restart, NOW + DAY - 1)).1);
        assert!(title(&told.after(&restart, NOW + DAY)).1);
        assert!(!title(&told.after(&restart, NOW + DAY + 1)).1);
        // It is done, and the next update asks anew.
        assert_eq!(told.after(&State::default(), NOW + DAY + 2), Then::Gone);
        let session = told.after(&after(Anew::Session), NOW + DAY + 3);
        assert_eq!(title(&session), ("Sign out to finish the update", true));
        // One of them at a time, and none while a restart isn't safe.
        assert!(title(&told.after(&restart, NOW + DAY + 4)).1);
        let broken = State {
            unfinished: true,
            ..restart
        };
        assert_eq!(
            title(&told.after(&broken, NOW + DAY + 5)),
            ("The update didn't finish", true)
        );
    }
}
