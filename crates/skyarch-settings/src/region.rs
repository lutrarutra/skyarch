//! Date, time & region: the clock, the time zone, the language and whose formats go with it.
//! systemd's services have them, for everyone on this computer, so polkit is asked about each
//! change.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk::prelude::*;
use gtk::{Orientation, glib};
use skyarch_system::Error;
use skyarch_system::region::{Manager, Region};
use skyarch_system::regions::{self, Generated};
use skyarch_ui::{self as ui, Dialog, Field, Row, Select, Toasts, Tone, Variant};

use crate::pieces::{Following, Place, Switch, away, keep, tried, window_of};

/// The page. Keep it for as long as its [`root`](Self::root) is shown.
#[derive(Debug)]
pub struct RegionPage {
    place: Place,
    toasts: Toasts,
    manager: RefCell<Option<Manager>>,
    now: RefCell<Region>,
    automatic: Switch,
    automatic_row: Row,
    clock: Row,
    set: gtk::Button,
    zone: Select,
    zones: RefCell<Vec<(String, String)>>,
    language: Select,
    formats: Select,
    languages: RefCell<Vec<(String, String)>>,
    /// Said when the language was chosen: what is missing, or when it's there.
    later: gtk::Box,
    following: RefCell<Vec<Following>>,
}

impl RegionPage {
    pub fn new(toasts: &Toasts) -> Rc<RegionPage> {
        let this = Rc::new_cyclic(|this: &std::rc::Weak<RegionPage>| {
            let page = gtk::Box::new(Orientation::Vertical, 12);
            page.append(&ui::heading("Date and time"));
            let list = ui::list();
            let asked = this.clone();
            let automatic = Switch::new(move |on| {
                if let Some(this) = asked.upgrade() {
                    this.ask(move |manager| manager.set_automatic(on));
                }
            });
            let automatic_row = Row::new("Set the clock from the network", "")
                .with_icon("lucide-clock-symbolic")
                .with(automatic.widget());
            list.append(automatic_row.root());
            let set = ui::button("Change", Variant::Outline);
            let asked = this.clone();
            set.connect_clicked(move |_| {
                if let Some(this) = asked.upgrade() {
                    this.set_clock();
                }
            });
            let clock = Row::new("", "")
                .with_icon("lucide-calendar-symbolic")
                .with(&set);
            list.append(clock.root());
            let zone = Select::searchable("Time zone");
            let asked = this.clone();
            zone.connect_chosen(move |id| {
                if let Some(this) = asked.upgrade() {
                    let id = id.to_owned();
                    this.ask(move |manager| manager.set_zone(&id));
                }
            });
            list.append(
                Row::new("Time zone", "")
                    .with_icon("lucide-globe-symbolic")
                    .with(zone.root())
                    .root(),
            );
            page.append(&list);

            page.append(&ui::heading("Language and formats"));
            let list = ui::list();
            let language = Select::searchable("Language");
            let asked = this.clone();
            language.connect_chosen(move |id| {
                if let Some(this) = asked.upgrade() {
                    let now = this.now.borrow().clone();
                    // Formats of the language's own go with it.
                    let own = now.formats == now.language;
                    let formats = if own { id } else { now.formats.as_str() };
                    this.set_language(id, formats);
                }
            });
            list.append(
                Row::new("Language", "Of apps that speak it")
                    .with_icon("lucide-languages-symbolic")
                    .with(language.root())
                    .root(),
            );
            let formats = Select::searchable("Formats");
            let asked = this.clone();
            formats.connect_chosen(move |id| {
                if let Some(this) = asked.upgrade() {
                    let language = this.now.borrow().language.clone();
                    this.set_language(&language, id);
                }
            });
            list.append(
                Row::new("Formats", "Dates, numbers, money and paper")
                    .with(formats.root())
                    .root(),
            );
            page.append(&list);
            let later = gtk::Box::new(Orientation::Vertical, 0);
            page.append(&later);
            RegionPage {
                place: Place::new(&page),
                toasts: toasts.clone(),
                manager: RefCell::default(),
                now: RefCell::default(),
                automatic,
                automatic_row,
                clock,
                set,
                zone,
                zones: RefCell::default(),
                language,
                formats,
                languages: RefCell::default(),
                later,
                following: RefCell::default(),
            }
        });
        let start = |this: &Rc<RegionPage>| {
            *this.following.borrow_mut() = vec![this.follow(), this.tick()];
        };
        this.place.connect_again(&this, start);
        start(&this);
        this
    }

    pub fn root(&self) -> &gtk::Widget {
        self.place.root()
    }

    fn follow(self: &Rc<Self>) -> Following {
        let page = Rc::downgrade(self);
        let missing = |this: &RegionPage, error: &Error| {
            this.place.show_error("lucide-clock-symbolic", error);
        };
        keep(async move {
            let opened = away(|| {
                let manager = Manager::system()?;
                let heard = manager.watch();
                let languages = (regions::languages(), Generated::read());
                Ok::<_, Error>((heard, manager, regions::zones(), languages))
            });
            let (heard, manager, zones, languages) = match opened.await {
                Some(Ok(opened)) => opened,
                Some(Err(error)) => {
                    if let Some(this) = page.upgrade() {
                        missing(&this, &error);
                    }
                    return;
                }
                None => return,
            };
            if let Some(this) = page.upgrade() {
                *this.manager.borrow_mut() = Some(manager);
                let zones = zones.into_iter().map(|zone| (zone.id, zone.name));
                *this.zones.borrow_mut() = zones.collect();
                let (languages, generated) = languages;
                let languages = languages.into_iter().map(|one| {
                    let name = if generated.has(&one.id) {
                        one.name
                    } else {
                        format!("{} (not generated yet)", one.name)
                    };
                    (one.id, name)
                });
                *this.languages.borrow_mut() = languages.collect();
            }
            while let Ok(now) = heard.recv().await {
                let Some(this) = page.upgrade() else { return };
                match now {
                    Ok(now) => this.show(now),
                    Err(error) => missing(&this, &error),
                }
            }
        })
    }

    /// Shows the time, a moment after each minute begins.
    fn tick(self: &Rc<Self>) -> Following {
        let page = Rc::downgrade(self);
        keep(async move {
            loop {
                let Some(this) = page.upgrade() else { return };
                this.show_time();
                drop(this);
                let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
                let second = since.map_or(0, |since| since.as_secs() % 60);
                glib::timeout_future(Duration::from_secs(60 - second)).await;
            }
        })
    }

    /// In the zone that is set: the one this program started with may be another.
    fn show_time(&self) {
        if let Some(now) = self.here(None)
            && let (Ok(time), Ok(date)) = (now.format("%H:%M"), now.format("%A, %-d %B %Y"))
        {
            self.clock.set_name(&time);
            self.clock.set_detail(&date);
        }
    }

    /// A moment of year, month, day, hour and minute in the zone that is set, or now.
    fn here(&self, at: Option<(i32, i32, i32, i32, i32)>) -> Option<glib::DateTime> {
        let id = self.now.borrow().zone.clone();
        let zone = glib::TimeZone::new(Some(id.as_str()).filter(|id| !id.is_empty()));
        match at {
            None => glib::DateTime::now(&zone).ok(),
            Some((year, month, day, hour, minute)) => {
                glib::DateTime::new(&zone, year, month, day, hour, minute, 0.0).ok()
            }
        }
    }

    fn show(&self, now: Region) {
        self.automatic.show(now.automatic);
        self.automatic_row.set_sensitive(now.can_be_automatic);
        self.automatic_row.set_detail(if now.can_be_automatic {
            ""
        } else {
            "No time service is installed (systemd-timesyncd)"
        });
        self.set.set_visible(!now.automatic);
        fill(&self.zone, &self.zones.borrow(), &now.zone);
        fill(&self.language, &self.languages.borrow(), &now.language);
        fill(&self.formats, &self.languages.borrow(), &now.formats);
        *self.now.borrow_mut() = now;
        self.show_time();
        self.place.show_page();
    }

    fn set_language(self: &Rc<Self>, language: &str, formats: &str) {
        let now = self.now.borrow().clone();
        let (language, formats) = (language.to_owned(), formats.to_owned());
        ui::clear(&self.later);
        let generated = Generated::read();
        let missing = [&language, &formats];
        if let Some(missing) = missing
            .into_iter()
            .find(|id| !id.is_empty() && !generated.has(id))
        {
            // localed is asked all the same: some systems' generates it.
            let words = format!(
                "{missing} isn't generated on this computer yet. If it's refused, take the # from \
                 its line in /etc/locale.gen and run locale-gen, both as root; then choose it here \
                 again."
            );
            self.later.append(&ui::notice(&words, Tone::Plain));
        }
        let this = Rc::downgrade(self);
        self.ask_then(
            move |manager| manager.set_language(&now, &language, &formats),
            move || {
                if let Some(this) = this.upgrade() {
                    ui::clear(&this.later);
                    let words = "Apps have it from your next login on.";
                    this.later.append(&ui::notice(words, Tone::Plain));
                }
            },
        );
    }

    fn set_clock(self: &Rc<Self>) {
        let (Some(window), Some(now)) = (window_of(self.root()), self.here(None)) else {
            return;
        };
        let dialog = Dialog::new(&window, "Date and time", "");
        let calendar = ui::calendar("Date");
        // A calendar of its own zone would show another day near midnight.
        calendar.set_year(now.year());
        calendar.set_month(now.month() - 1);
        calendar.set_day(now.day_of_month());
        dialog.body().append(&calendar);
        let hour = ui::spin("Hour", (0.0, 23.0), 1.0);
        hour.set_value(f64::from(now.hour()));
        let minute = ui::spin("Minute", (0.0, 59.0), 1.0);
        minute.set_value(f64::from(now.minute()));
        let time = gtk::Box::new(Orientation::Horizontal, 12);
        time.set_homogeneous(true);
        time.append(Field::new("Hour", &hour).root());
        time.append(Field::new("Minute", &minute).root());
        dialog.body().append(&time);
        dialog.add_cancel("Cancel");
        let (this, closed) = (Rc::downgrade(self), dialog.window().downgrade());
        dialog
            .add_action("Set", Variant::Solid)
            .connect_clicked(move |_| {
                let Some(this) = this.upgrade() else { return };
                let chosen = this.here(Some((
                    calendar.year(),
                    calendar.month() + 1,
                    calendar.day(),
                    hour.value_as_int(),
                    minute.value_as_int(),
                )));
                let seconds = chosen.and_then(|time| u64::try_from(time.to_unix()).ok());
                let Some(seconds) = seconds else {
                    this.toasts.show("There is no such time.", Tone::Bad);
                    return;
                };
                let time = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
                let shown = Rc::downgrade(&this);
                this.ask_then(
                    move |manager| manager.set_time(time),
                    move || {
                        if let Some(this) = shown.upgrade() {
                            this.show_time();
                        }
                    },
                );
                if let Some(window) = closed.upgrade() {
                    window.close();
                }
            });
        dialog.present();
    }

    fn ask(self: &Rc<Self>, work: impl FnOnce(&Manager) -> Result<(), Error> + Send + 'static) {
        self.ask_then(work, || {});
    }

    /// Asks a service, and shows what is true again when it refused.
    fn ask_then(
        self: &Rc<Self>,
        work: impl FnOnce(&Manager) -> Result<(), Error> + Send + 'static,
        done: impl FnOnce() + 'static,
    ) {
        let Some(manager) = self.manager.borrow().clone() else {
            return;
        };
        let this = self.clone();
        glib::spawn_future_local(async move {
            if tried(this.toasts.clone(), move || work(&manager)).await {
                done();
            } else {
                let now = this.now.borrow().clone();
                this.show(now);
            }
        });
    }
}

/// The choices of a list, and what is set, also when the list doesn't have it.
fn fill(select: &Select, choices: &[(String, String)], now: &str) {
    if now.is_empty() || choices.iter().any(|(id, _)| id == now) {
        select.set_choices(choices);
    } else {
        let mut choices = choices.to_vec();
        choices.insert(0, (now.to_owned(), now.to_owned()));
        select.set_choices(&choices);
    }
    select.choose(Some(now));
}
