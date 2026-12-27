//! Updates: whether all is up to date, what comes, and one button that installs all of it. skyarch's daemon looks and has
//! it installed (`skyarch_system::updates`); this only shows it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{Label, Orientation, glib};
use skyarch_own::{Places, Runs};
use skyarch_system::Error;
use skyarch_system::updates::{Anew, Daemon, Found, Item, Last, News, Part, State, Updates};
use skyarch_ui::{self as ui, Row, Sidebar, Toasts, Tone, Variant};

use crate::pieces::{Following, Place, Rows, Switch, Warning, away, keep, tried};

/// The page's name in the window, and its icon.
pub const NAME: &str = "updates";
pub const ICON: &str = "lucide-refresh-cw-symbolic";

/// The page. Keep it for as long as it's shown.
pub struct UpdatesPage {
    place: Place,
    updates: Arc<dyn Updates>,
    toasts: Toasts,
    row: Row,
    check: gtk::Button,
    update: gtk::Button,
    /// The same, where it is better to wait.
    anyway: gtk::Button,
    stop: gtk::Button,
    bar: gtk::ProgressBar,
    wrong: Label,
    /// What went wrong beside an update that is done, and the reason to wait.
    beside: Warning,
    hold: Warning,
    anew: gtk::Box,
    anew_row: Row,
    anew_button: gtk::Button,
    own: Label,
    news_part: gtk::Box,
    news: Rows<News>,
    coming: gtk::Box,
    parts: Rows<(Kind, Part)>,
    careful: Warning,
    held: Label,
    daily: Switch,
    last_part: gtk::Box,
    last: Rows<Last>,
    shown: RefCell<State>,
    following: RefCell<Option<Following>>,
}

impl std::fmt::Debug for UpdatesPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdatesPage").finish_non_exhaustive()
    }
}

/// Where something comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Skyarch,
    System,
    Apps,
}

impl UpdatesPage {
    pub fn new(toasts: &Toasts) -> Rc<UpdatesPage> {
        UpdatesPage::with(Arc::new(Daemon), toasts)
    }

    /// One that shows what `updates` says.
    pub fn with(updates: Arc<dyn Updates>, toasts: &Toasts) -> Rc<UpdatesPage> {
        let page = gtk::Box::new(Orientation::Vertical, 12);
        let check = ui::button("Check now", Variant::Outline);
        let update = ui::button("Update", Variant::Solid);
        let anyway = ui::button("Update anyway", Variant::Outline);
        let stop = ui::button("Stop", Variant::Outline);
        let bar = ui::progress("How far it is");
        let wrong = ui::muted("");
        wrong.add_css_class("ui-error");
        let row = Row::new("", "")
            .with_icon(ICON)
            .with(&check)
            .with(&update)
            .with(&anyway)
            .with(&stop)
            .under(&bar)
            .under(&wrong);
        let list = ui::list();
        list.append(row.root());
        page.append(&list);
        let (beside, hold) = (Warning::default(), Warning::default());
        page.append(beside.root());
        page.append(hold.root());

        let anew = ui::list();
        let anew_button = ui::button("", Variant::Outline);
        let anew_row = Row::new("", "")
            .with_icon("lucide-rotate-cw-symbolic")
            .with(&anew_button);
        anew.append(anew_row.root());
        page.append(&anew);
        let own = ui::muted("");
        page.append(&own);

        let news_part = gtk::Box::new(Orientation::Vertical, 12);
        news_part.append(&ui::heading("News from Arch since your last update"));
        news_part.append(&ui::detail(
            "Now and then one says that something is to be done by hand first. Have a look before you update.",
        ));
        let news = Rows::new();
        news_part.append(news.list());
        page.append(&news_part);

        let coming = gtk::Box::new(Orientation::Vertical, 12);
        coming.append(&ui::heading("What comes"));
        let parts = Rows::new();
        coming.append(parts.list());
        let careful = Warning::default();
        coming.append(careful.root());
        let held = ui::muted("");
        coming.append(&held);
        page.append(&coming);

        let last_part = gtk::Box::new(Orientation::Vertical, 12);
        last_part.append(&ui::heading("Last update"));
        let last = Rows::new();
        last_part.append(last.list());
        page.append(&last_part);

        page.append(&ui::heading("By itself"));
        let this: Rc<RefCell<std::rc::Weak<UpdatesPage>>> = Rc::default();
        let asked = this.clone();
        let daily = Switch::new(move |on| {
            if let Some(page) = asked.borrow().upgrade() {
                page.set_daily(on);
            }
        });
        let itself = ui::list();
        itself.append(
            Row::new(
                "Look for updates once a day",
                "It only looks, and installs nothing before you say so. It waits for a network that isn't metered, and \
                 looks less often on battery.",
            )
            .with(daily.widget())
            .root(),
        );
        page.append(&itself);

        let page = Rc::new(UpdatesPage {
            place: Place::new(&page),
            updates,
            toasts: toasts.clone(),
            row,
            check,
            update,
            anyway,
            stop,
            bar,
            wrong,
            beside,
            hold,
            anew,
            anew_row,
            anew_button,
            own,
            news_part,
            news,
            coming,
            parts,
            careful,
            held,
            daily,
            last_part,
            last,
            shown: RefCell::default(),
            following: RefCell::default(),
        });
        *this.borrow_mut() = Rc::downgrade(&page);
        page.connect();
        page.place.connect_again(&page, UpdatesPage::follow);
        page.follow();
        page
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    fn connect(self: &Rc<Self>) {
        type Asks = fn(&dyn Updates) -> Result<(), Error>;
        let act = |button: &gtk::Button, what: Asks| {
            let this = Rc::downgrade(self);
            button.connect_clicked(move |button| {
                if let Some(this) = this.upgrade() {
                    this.ask(button, what);
                }
            });
        };
        act(&self.check, |updates| updates.check());
        act(&self.update, |updates| updates.update());
        act(&self.anyway, |updates| updates.update());
        act(&self.stop, |updates| updates.stop());
        act(&self.anew_button, |updates| updates.start_anew());
        let this = Rc::downgrade(self);
        // Something may have been updated in a terminal meanwhile.
        self.place.root().connect_map(move |_| {
            if let Some(this) = this.upgrade() {
                this.read();
            }
        });
    }

    fn ask(&self, button: &gtk::Button, what: fn(&dyn Updates) -> Result<(), Error>) {
        button.set_sensitive(false);
        let (updates, button) = (self.updates.clone(), button.clone());
        let done = tried(self.toasts.clone(), move || what(updates.as_ref()));
        glib::spawn_future_local(async move {
            done.await;
            button.set_sensitive(true);
        });
    }

    fn set_daily(self: &Rc<Self>, on: bool) {
        let updates = self.updates.clone();
        let done = tried(self.toasts.clone(), move || updates.set_daily(on));
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if !done.await
                && let Some(this) = this.upgrade()
            {
                this.daily.show(!on);
            }
        });
    }

    fn follow(self: &Rc<Self>) {
        let (this, updates) = (Rc::downgrade(self), self.updates.clone());
        *self.following.borrow_mut() = Some(keep(async move {
            let told = away(move || updates.follow()).await;
            let Some(page) = this.upgrade() else { return };
            match told {
                Some(Ok(told)) => {
                    drop(page);
                    while let Ok(state) = told.recv().await {
                        let Some(page) = this.upgrade() else { return };
                        match state {
                            Some(state) => page.show(state),
                            None => page.show_missing(),
                        }
                    }
                }
                Some(Err(error)) => page.place.show_error(ICON, &error),
                None => {}
            }
        }));
    }

    fn show_missing(&self) {
        let missing = Error::Missing("The skyarch daemon".into());
        self.place.show_error(ICON, &missing);
    }

    fn read(self: &Rc<Self>) {
        let (this, updates) = (Rc::downgrade(self), self.updates.clone());
        glib::spawn_future_local(async move {
            let state = away(move || updates.state()).await;
            // Not to be asked: what is followed says so.
            if let (Some(this), Some(Ok(state))) = (this.upgrade(), state) {
                this.show(state);
            }
        });
    }

    fn show(self: &Rc<Self>, state: State) {
        self.place.show_page();
        let (name, detail) = words(&state);
        self.row.set_name(&name);
        self.row.set_detail(&detail);
        let busy = state.busy.as_ref();
        let waiting = busy.is_none() && !state.found.is_empty();
        self.check.set_visible(busy.is_none());
        self.update.set_visible(waiting && state.hold.is_none());
        self.anyway.set_visible(waiting && state.hold.is_some());
        self.stop.set_visible(busy.is_some_and(|busy| busy.stops));
        self.bar.set_visible(busy.is_some());
        match busy.and_then(|busy| busy.percent) {
            Some(percent) => self.bar.set_fraction(f64::from(percent) / 100.0),
            None => self.bar.pulse(),
        }

        let ended = state.ended.as_ref().filter(|_| busy.is_none());
        let failed = ended.filter(|ended| !ended.ok).map(|ended| &ended.why);
        let wrong = failed
            .or(busy.is_none().then_some(&state.problem))
            .filter(|why| !why.is_empty());
        self.wrong.set_visible(wrong.is_some());
        self.wrong
            .set_text(&wrong.map(|why| sentence(why)).unwrap_or_default());
        let beside = ended
            .filter(|ended| ended.ok)
            .map(|ended| sentence(&ended.why));
        self.beside.show(&beside.unwrap_or_default());
        let hold = state.hold.as_ref().filter(|_| waiting);
        let hold = hold.map(|hold| {
            let why = sentence(&hold.why);
            format!(
                "{why} It is best to wait, until {} at most.",
                day(hold.until, false)
            )
        });
        self.hold.show(&hold.unwrap_or_default());

        let (name, button) = match state.anew {
            Anew::Computer => ("Restart to finish the update", "Restart…"),
            Anew::Session => ("Sign out to finish the update", "Sign out…"),
            Anew::Nothing => ("", ""),
        };
        self.anew
            .set_visible(!name.is_empty() && busy.is_none() && !state.changing);
        self.anew_row.set_name(name);
        self.anew_row.set_detail(&state.anew_why);
        self.anew_button.set_label(button);
        let own = Places::user().map(|places| places.runs());
        let own = own.and_then(|runs| of_own(&runs, &state));
        self.own.set_visible(own.is_some());
        self.own.set_text(own.unwrap_or_default());

        self.news_part.set_visible(!state.news.is_empty());
        self.news
            .show(state.news.clone(), |one| news_row(one, &self.toasts));
        self.coming.set_visible(!state.found.is_empty());
        let found = &state.found;
        let parts = [
            (Kind::Skyarch, &found.skyarch),
            (Kind::System, &found.system),
            (Kind::Apps, &found.apps),
        ];
        let parts = parts.into_iter().filter(|(_, part)| !part.items.is_empty());
        self.parts.show(
            parts.map(|(kind, part)| (kind, part.clone())).collect(),
            |(kind, part)| part_row(*kind, part),
        );
        self.careful.show(&careful(found));
        self.held.set_visible(!found.held.is_empty());
        self.held.set_text(&format!(
            "Your settings of pacman hold back: {}.",
            found.held.join(", ")
        ));

        self.last_part.set_visible(state.last.is_some());
        self.last
            .show(state.last.iter().cloned().collect(), last_row);
        self.daily.show(state.daily);

        let done = ended.is_some_and(|ended| ended.ok && ended.why.is_empty());
        let before = self.shown.replace(state.clone());
        if done && before.busy.is_some_and(|busy| busy.installs) && self.place.root().is_mapped() {
            self.toasts.show("Everything is updated.", Tone::Good);
        }
    }
}

/// Shows at `sidebar`'s entry while something waits. Keep what comes back for as long.
pub fn mark(sidebar: &Rc<Sidebar>) -> Following {
    let sidebar = Rc::downgrade(sidebar);
    keep(async move {
        let Some(Ok(told)) = away(|| Daemon.follow()).await else {
            return;
        };
        while let Ok(state) = told.recv().await {
            let Some(sidebar) = sidebar.upgrade() else {
                return;
            };
            let waits = state.is_some_and(|state| {
                state.unfinished
                    || state.anew != Anew::Nothing
                    || !state.found.is_empty() && state.hold.is_none()
            });
            sidebar.mark(NAME, waits.then_some("Something waits here"));
        }
    })
}

/// How it stands, and more about it.
fn words(state: &State) -> (String, String) {
    if let Some(busy) = &state.busy {
        let name = match busy.installs {
            true => "Updating",
            false => "Checking for updates",
        };
        return (
            name.into(),
            format!("{}.", busy.words.trim_end_matches('.')),
        );
    }
    let checked = state
        .checked
        .map(|at| format!("Checked {}.", day(at, true)));
    if state.unfinished {
        let name = "The update didn't finish";
        return (name.into(), checked.unwrap_or_default());
    }
    if state.found.is_empty() {
        return match checked {
            Some(checked) => ("Up to date".into(), checked),
            None => (
                "Not checked yet".into(),
                "See whether there is something new for the system and your apps.".into(),
            ),
        };
    }
    let name = match (state.found.count(), &state.hold) {
        (_, Some(_)) => "Better wait with the updates".into(),
        (1, None) => "1 update is waiting".into(),
        (n, None) => format!("{n} updates are waiting"),
    };
    let size = size(state.found.download());
    (name, format!("{size} {}", checked.unwrap_or_default()))
}

fn size(download: u64) -> String {
    match download {
        0 => "Downloaded already.".into(),
        bytes => format!("{} to download.", glib::format_size(bytes)),
    }
}

/// `today at 14:05`, `yesterday at 9:00`, `on 3 December`: of a time in seconds since 1970.
fn day(at: i64, past: bool) -> String {
    let now = glib::DateTime::now_local().ok();
    let then = glib::DateTime::from_unix_local(at).ok();
    let (Some(now), Some(then)) = (now, then) else {
        return String::new();
    };
    said_day(&then, &now, past)
}

fn said_day(then: &glib::DateTime, now: &glib::DateTime, past: bool) -> String {
    let format = |form: &str| then.format(form).map(String::from).unwrap_or_default();
    let is =
        |day: &glib::DateTime| (day.year(), day.day_of_year()) == (then.year(), then.day_of_year());
    let near = |days: i32| now.add_days(days).is_ok_and(|day| is(&day));
    let time = format("%H:%M");
    match () {
        () if near(0) => format!("today at {time}"),
        () if past && near(-1) => format!("yesterday at {time}"),
        () if !past && near(1) => format!("tomorrow at {time}"),
        () => {
            let year = match then.year() == now.year() {
                true => "",
                false => " %Y",
            };
            let on = if past { "on " } else { "" };
            format!("{on}{}", format(&format!("%-d %B{year}")))
        }
    }
}

fn sentence(why: &str) -> String {
    match why {
        "" => String::new(),
        why => skyarch_system::agents::said(why),
    }
}

/// What becomes of a skyarch of the person's own.
fn of_own(runs: &Runs, state: &State) -> Option<&'static str> {
    match runs {
        Runs::Own(_) | Runs::AfterLogin(_) if !state.found.skyarch.items.is_empty() => Some(
            "You use your own version of skyarch. After this update the official one runs, until your changes are carried \
             over to it: ask the agent for that.",
        ),
        Runs::Outdated(_) => Some(
            "The official skyarch runs since it was updated, until your own changes are carried over to it: ask the \
             agent for that.",
        ),
        _ => None,
    }
}

/// What the person has to know before they agree.
fn careful(found: &Found) -> String {
    let mut all = Vec::new();
    if !found.goes.is_empty() {
        all.push(format!("Removed along with it: {}.", found.goes.join(", ")));
    }
    if !found.unsigned.is_empty() {
        all.push(format!(
            "It isn't checked who made the packages of: {}.",
            found.unsigned.join(", ")
        ));
    }
    for app in found
        .apps
        .items
        .iter()
        .filter(|app| !app.reaches.is_empty())
    {
        all.push(format!(
            "The new version of {} may also reach {}.",
            app.name,
            app.reaches.join(", ")
        ));
    }
    all.join("\n")
}

fn count(n: usize, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

fn part_row(kind: Kind, part: &Part) -> gtk::Widget {
    let (name, icon, one) = match kind {
        Kind::Skyarch => ("skyarch", "lucide-bot-symbolic", "package"),
        Kind::System => ("System", "lucide-laptop-symbolic", "package"),
        Kind::Apps => ("Apps", "lucide-layout-grid-symbolic", "app"),
    };
    let detail = format!("{}. {}", count(part.items.len(), one), size(part.download));
    unfolds(Row::new(name, &detail).with_icon(icon), &part.items)
}

fn last_row(last: &Last) -> gtk::Widget {
    let mut on = day(last.at, true);
    if let Some(first) = on.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let row = Row::new(&on, &count(last.items.len(), "package"));
    unfolds(row.with_icon("lucide-clock-symbolic"), &last.items)
}

/// `row` as a button that shows all of `items`.
fn unfolds(row: Row, items: &[Item]) -> gtk::Widget {
    let grid = gtk::Grid::new();
    grid.add_css_class("update-items");
    for (at, item) in (0..).zip(items) {
        let name = Label::new(Some(&item.name));
        name.set_xalign(0.0);
        name.set_wrap(true);
        grid.attach(&name, 0, at, 1, 1);
        let versions = match (item.from.as_str(), item.to.as_str()) {
            (_, "") => String::new(),
            ("", to) => format!("new, {to}"),
            (from, to) => format!("{from} → {to}"),
        };
        let versions = ui::muted(&versions);
        versions.set_hexpand(true);
        versions.set_xalign(1.0);
        versions.set_justify(gtk::Justification::Right);
        grid.attach(&versions, 1, at, 1, 1);
    }
    let button = row.into_button(|_| {});
    let whole = gtk::Box::new(Orientation::Vertical, 0);
    whole.append(&button);
    whole.append(&ui::opener(&button, &grid));
    whole.upcast()
}

fn news_row(one: &News, toasts: &Toasts) -> gtk::Widget {
    let (link, toasts) = (one.link.clone(), toasts.clone());
    let row = Row::new(&one.title, &format!("Published {}", day(one.at, true)));
    let button = row
        .with_icon("lucide-external-link-symbolic")
        .into_button(move |button| {
            let toasts = toasts.clone();
            let window = crate::pieces::window_of(button);
            gtk::UriLauncher::new(&link).launch(
                window.as_ref(),
                None::<&gtk::gio::Cancellable>,
                move |done| {
                    if let Err(error) = done {
                        toasts.show(error.message(), Tone::Bad);
                    }
                },
            );
        });
    button.upcast()
}

#[cfg(test)]
mod tests {
    use skyarch_system::updates::{Busy, Hold};

    use super::*;

    fn state(items: usize) -> State {
        let items = (0..items).map(|n| Item {
            name: format!("p{n}"),
            ..Item::default()
        });
        State {
            checked: glib::DateTime::now_local().ok().map(|now| now.to_unix()),
            found: Found {
                system: Part {
                    items: items.collect(),
                    download: 31_000_000,
                },
                ..Found::default()
            },
            ..State::default()
        }
    }

    #[test]
    fn it_says_in_a_sentence_how_it_stands() {
        assert_eq!(words(&State::default()).0, "Not checked yet");
        let (name, detail) = words(&state(0));
        assert_eq!(name, "Up to date");
        assert!(detail.starts_with("Checked today at "), "{detail}");
        assert_eq!(words(&state(1)).0, "1 update is waiting");
        let unfinished = State {
            unfinished: true,
            ..state(1)
        };
        assert_eq!(words(&unfinished).0, "The update didn't finish");
        let mut several = state(12);
        assert_eq!(words(&several).0, "12 updates are waiting");
        assert!(words(&several).1.contains("MB to download. Checked today"));
        several.hold = Some(Hold::default());
        assert_eq!(words(&several).0, "Better wait with the updates");
        several.busy = Some(Busy {
            installs: true,
            words: "Fetching packages: 40%".into(),
            ..Busy::default()
        });
        let busy = ("Updating".into(), "Fetching packages: 40%.".into());
        assert_eq!(words(&several), busy);
    }

    #[test]
    fn days_are_named_as_people_do() {
        let zone = glib::TimeZone::utc();
        let at = |year, month, day, hour| {
            glib::DateTime::new(&zone, year, month, day, hour, 5, 0.0).unwrap()
        };
        let now = at(2027, 1, 1, 14);
        let past = |then| said_day(&then, &now, true);
        assert_eq!(past(at(2027, 1, 1, 9)), "today at 09:05");
        assert_eq!(past(at(2026, 12, 31, 23)), "yesterday at 23:05");
        assert!(past(at(2026, 12, 30, 23)).ends_with("2026"));
        let ahead = said_day(&at(2027, 1, 2, 8), &now, false);
        assert_eq!(ahead, "tomorrow at 08:05");
        assert!(!said_day(&at(2027, 1, 5, 8), &now, false).contains("2027"));
    }

    #[test]
    fn what_isnt_expected_is_said() {
        let mut found = Found::default();
        assert_eq!(careful(&found), "");
        found.goes = vec!["vlc".into()];
        found.apps.items = vec![Item {
            name: "Maps".into(),
            reaches: vec!["the network".into(), "your files".into()],
            ..Item::default()
        }];
        let lines = careful(&found);
        assert_eq!(
            lines.lines().collect::<Vec<_>>(),
            [
                "Removed along with it: vlc.",
                "The new version of Maps may also reach the network, your files."
            ]
        );
    }

    #[test]
    fn who_has_their_own_skyarch_is_told_what_an_update_does() {
        let own = Runs::Own(skyarch_own::Build::default());
        assert_eq!(of_own(&own, &state(3)), None);
        let mut with = state(3);
        with.found.skyarch = with.found.system.clone();
        assert!(
            of_own(&own, &with)
                .unwrap()
                .contains("the official one runs")
        );
        assert_eq!(of_own(&Runs::Official, &with), None);
        assert!(of_own(&Runs::Outdated(skyarch_own::Build::default()), &state(0)).is_some());
    }
}
