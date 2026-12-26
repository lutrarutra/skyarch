//! What the computer does when nobody uses it: a part of the Power page. skyarch's own service
//! does it and says how it is; nothing is counted here.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Align, Orientation, glib};
use skyarch_system::Error;
use skyarch_system::idle::{After, AfterChoice, Choice, Holder, Idle, Lid, Service};
use skyarch_ui::{self as ui, Row, Select, Toasts, Variant};

use crate::pieces::{Following, Rows, Warning, away, keep, tried};
use crate::shortcuts::say_keys;

/// The times to choose from, in minutes; 0 is never.
const TIMES: [u32; 11] = [1, 2, 3, 5, 10, 15, 20, 30, 60, 120, 0];
/// For how long it can be kept awake; 0 until that is turned off.
const AWAKE: [u32; 5] = [30, 60, 120, 240, 0];
const NOT_AWAKE: &str = "off";
/// The one shown while a time runs.
const RUNNING: &str = "running";

const LIDS: [(&str, &str, Lid); 3] = [
    ("suspend", "Suspend", Lid::Suspend),
    ("lock", "Lock and turn the screen off", Lid::Lock),
    ("nothing", "Nothing", Lid::Nothing),
];

/// The part. Keep it for as long as its [`root`](Self::root) is shown.
#[derive(Debug)]
pub struct IdlePart {
    root: gtk::Box,
    toasts: Toasts,
    service: RefCell<Option<Service>>,
    now: RefCell<Idle>,
    /// What doesn't work, or that the service isn't there.
    warning: Warning,
    rest: gtk::Box,
    awake: Select,
    held: Row,
    /// Those the person can end.
    holders: Rows<Holder>,
    plugged_heading: gtk::Label,
    plugged: Times,
    battery_part: gtk::Box,
    battery: Times,
    lid: Select,
    lid_row: Row,
    lid_list: gtk::Box,
    following: RefCell<Option<Following>>,
}

/// The three times that hold on the battery, or plugged in.
#[derive(Debug)]
struct Times {
    list: gtk::Box,
    screen: Select,
    lock: Select,
    suspend: Select,
}

impl IdlePart {
    pub fn new(toasts: &Toasts) -> Rc<IdlePart> {
        let this = Rc::new_cyclic(|this: &std::rc::Weak<IdlePart>| {
            let root = gtk::Box::new(Orientation::Vertical, 12);
            root.append(&ui::heading("When nobody uses the computer"));
            let warning = Warning::default();
            root.append(warning.root());
            let rest = gtk::Box::new(Orientation::Vertical, 12);
            rest.set_visible(false);
            root.append(&rest);

            let list = ui::list();
            let awake = Select::new("Keep awake");
            let asked = this.clone();
            awake.connect_chosen(move |id| {
                if let Some(this) = asked.upgrade() {
                    this.keep_awake(id);
                }
            });
            let row = Row::new(
                "Keep awake",
                "The screen stays on, and nothing is locked or suspended",
            );
            let row = row.with_icon("lucide-sun-symbolic").with(awake.root());
            list.append(row.root());
            let held = Row::new("Kept awake at the moment", "");
            list.append(held.root());
            let lock = ui::button("Lock now", Variant::Outline);
            lock.set_valign(Align::Center);
            let asked = this.clone();
            lock.connect_clicked(move |_| {
                if let Some(this) = asked.upgrade() {
                    this.ask(Service::lock);
                }
            });
            let row = Row::new("Lock", "");
            let row = row.with_icon("lucide-lock-symbolic").with(&lock);
            list.append(row.root());
            say_keys(row, "lock");
            rest.append(&list);
            let holders = Rows::new();
            rest.append(holders.list());

            let times = |spoken: &str, change: fn(AfterChoice) -> Choice| {
                let asked = this.clone();
                Times::new(spoken, move |after| {
                    if let Some(this) = asked.upgrade() {
                        this.ask(move |service| service.choose(change(after)));
                    }
                })
            };
            let plugged = times("plugged in", |plugged| Choice {
                plugged,
                ..Choice::default()
            });
            let battery = times("on battery", |battery| Choice {
                battery,
                ..Choice::default()
            });
            let battery_part = gtk::Box::new(Orientation::Vertical, 12);
            battery_part.append(&ui::muted("On battery"));
            battery_part.append(&battery.list);
            rest.append(&battery_part);
            let plugged_heading = ui::muted("Plugged in");
            rest.append(&plugged_heading);
            rest.append(&plugged.list);

            let lid = Select::new("Closing the lid");
            lid.set_choices(&LIDS.map(|(id, words, _)| (id, words)));
            let asked = this.clone();
            lid.connect_chosen(move |id| {
                let chosen = LIDS.iter().find(|one| one.0 == id).map(|one| one.2);
                if let (Some(this), Some(_)) = (asked.upgrade(), chosen) {
                    this.ask(move |service| {
                        service.choose(Choice {
                            lid: chosen,
                            ..Choice::default()
                        })
                    });
                }
            });
            let lid_row = Row::new("Closing the lid", "")
                .with_icon("lucide-laptop-symbolic")
                .with(lid.root());
            let lid_list = ui::list();
            lid_list.append(lid_row.root());
            rest.append(&lid_list);
            IdlePart {
                root,
                toasts: toasts.clone(),
                service: RefCell::default(),
                now: RefCell::default(),
                warning,
                rest,
                awake,
                held,
                holders,
                plugged_heading,
                plugged,
                battery_part,
                battery,
                lid,
                lid_row,
                lid_list,
                following: RefCell::default(),
            }
        });
        let part = Rc::downgrade(&this);
        *this.following.borrow_mut() = Some(keep(async move {
            let opened = away(|| Service::session().map(|s| (s.watch(), s))).await;
            let (heard, service) = match opened {
                Some(Ok(opened)) => opened,
                Some(Err(error)) => {
                    if let Some(this) = part.upgrade() {
                        this.missing(&error);
                    }
                    return;
                }
                None => return,
            };
            if let Some(this) = part.upgrade() {
                *this.service.borrow_mut() = Some(service);
            }
            while let Ok(now) = heard.recv().await {
                let Some(this) = part.upgrade() else { return };
                match now {
                    Ok(now) => this.show(now),
                    Err(error) => this.missing(&error),
                }
            }
        }));
        this
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    fn missing(&self, error: &Error) {
        self.rest.set_visible(false);
        self.warning.show(&format!(
            "The screen stays on, and nothing is locked by itself. {error}"
        ));
    }

    fn show(self: &Rc<Self>, now: Idle) {
        self.warning.show(&now.problem);
        self.rest.set_visible(true);

        let mut choices = vec![(NOT_AWAKE.to_owned(), "No".to_owned())];
        if let Some(until) = now.awake.filter(|until| *until > 0) {
            choices.push((RUNNING.into(), format!("Until {}", clock(until))));
        }
        choices.extend(AWAKE.iter().map(|minutes| {
            let words = match minutes {
                0 => "Until I turn it off".into(),
                minutes => format!("For {}", span(*minutes)),
            };
            (minutes.to_string(), words)
        }));
        self.awake.set_choices(&choices);
        self.awake.choose(Some(match now.awake {
            None => NOT_AWAKE,
            Some(0) => "0",
            Some(_) => RUNNING,
        }));

        self.held.root().set_visible(!now.held.is_empty());
        self.held.set_detail(&now.held.join("\n"));
        self.holders.list().set_visible(!now.holders.is_empty());
        self.holders
            .show(now.holders.clone(), |holder| self.holder(holder));
        self.battery_part.set_visible(now.has_battery);
        self.plugged_heading.set_visible(now.has_battery);
        self.battery.show(now.battery);
        self.plugged.show(now.plugged);

        self.lid_list.set_visible(now.has_lid);
        let lid = LIDS.iter().find(|one| one.2 == now.lid);
        self.lid.choose(lid.map(|one| one.0));
        self.lid_row.set_detail(match now.lid {
            Lid::Nothing => "It stays on and unlocked in the bag, and gets warm",
            _ => "With another display on, the computer goes on",
        });
        *self.now.borrow_mut() = now;
    }

    /// A program that keeps the screen on. Its words are its own, and the row says so.
    fn holder(self: &Rc<Self>, holder: &Holder) -> gtk::Widget {
        let end = ui::button("End", Variant::Outline);
        end.set_valign(Align::Center);
        ui::speak(&end, &format!("End for {}", holder.name));
        let (this, id) = (Rc::downgrade(self), holder.id);
        end.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.ask(move |service| service.end(id));
            }
        });
        let detail = match holder.reason.is_empty() {
            true => "It keeps the screen on".to_owned(),
            false => format!("It keeps the screen on, and says why: “{}”", holder.reason),
        };
        Row::new(&format!("Calls itself “{}”", holder.name), &detail)
            .with(&end)
            .root()
            .clone()
            .upcast()
    }

    fn keep_awake(self: &Rc<Self>, id: &str) {
        match id.parse::<u32>() {
            Ok(minutes) => self.ask(move |service| service.keep_awake(minutes)),
            Err(_) if id == NOT_AWAKE => self.ask(Service::rest),
            // It runs already.
            Err(_) => {}
        }
    }

    fn ask(self: &Rc<Self>, work: impl FnOnce(&Service) -> Result<(), Error> + Send + 'static) {
        let Some(service) = self.service.borrow().clone() else {
            return;
        };
        let this = self.clone();
        glib::spawn_future_local(async move {
            if !tried(this.toasts.clone(), move || work(&service)).await {
                // Back to what is true.
                let now = this.now.borrow().clone();
                this.show(now);
            }
        });
    }
}

impl Times {
    /// `change` hears what the person chooses of them.
    fn new(spoken: &str, change: impl Fn(AfterChoice) + 'static) -> Times {
        let list = ui::list();
        let change = Rc::new(change);
        let row = |name: &str, icon: &str, of: fn(u32) -> AfterChoice| {
            let select = Select::new(&format!("{name}, {spoken}"));
            let change = change.clone();
            select.connect_chosen(move |id| {
                if let Ok(minutes) = id.parse() {
                    change(of(minutes));
                }
            });
            let row = Row::new(name, "").with_icon(icon).with(select.root());
            list.append(row.root());
            select
        };
        let screen = row(
            "Turn the screen off after",
            "lucide-monitor-symbolic",
            |minutes| AfterChoice {
                screen: Some(minutes),
                ..AfterChoice::default()
            },
        );
        let lock = row("Lock after", "lucide-lock-symbolic", |minutes| {
            AfterChoice {
                lock: Some(minutes),
                ..AfterChoice::default()
            }
        });
        let suspend = row("Suspend after", "lucide-moon-symbolic", |minutes| {
            AfterChoice {
                suspend: Some(minutes),
                ..AfterChoice::default()
            }
        });
        Times {
            list,
            screen,
            lock,
            suspend,
        }
    }

    fn show(&self, now: After) {
        for (select, minutes) in [
            (&self.screen, now.screen),
            (&self.lock, now.lock),
            (&self.suspend, now.suspend),
        ] {
            select.set_choices(&times(minutes));
            select.choose(Some(&minutes.to_string()));
        }
    }
}

/// What there is to choose, with `now` among it.
fn times(now: u32) -> Vec<(String, String)> {
    let mut all = TIMES.to_vec();
    if !all.contains(&now) {
        all.push(now);
    }
    // Never comes last.
    all.sort_by_key(|minutes| minutes.wrapping_sub(1));
    let words = |minutes| match minutes {
        0 => "Never".into(),
        minutes => span(minutes),
    };
    all.into_iter()
        .map(|minutes| (minutes.to_string(), words(minutes)))
        .collect()
}

fn span(minutes: u32) -> String {
    let some = |count: u32, one: &str| match count {
        1 => format!("1 {one}"),
        count => format!("{count} {one}s"),
    };
    match (minutes / 60, minutes % 60) {
        (0, minutes) => some(minutes, "minute"),
        (hours, 0) => some(hours, "hour"),
        (hours, minutes) => format!("{} {}", some(hours, "hour"), some(minutes, "minute")),
    }
}

/// The time of day, as the person's language writes it.
fn clock(seconds: u64) -> String {
    let time = i64::try_from(seconds)
        .ok()
        .and_then(|seconds| glib::DateTime::from_unix_local(seconds).ok());
    time.and_then(|time| time.format("%R").ok())
        .map(|text| text.to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_times_in_words() {
        assert_eq!(span(1), "1 minute");
        assert_eq!(span(60), "1 hour");
        assert_eq!(span(150), "2 hours 30 minutes");
        let known = times(0);
        assert_eq!(known.len(), TIMES.len());
        assert_eq!(known.last().unwrap().1, "Never");
        // One that somebody wrote into the file.
        let own = times(7);
        assert_eq!(own[4], ("7".into(), "7 minutes".into()));
    }
}
