//! Display: how bright the screen is, how each display is set and where it stands, and the night
//! light. A change of a display is tried at once, and goes back unless the person says that they
//! see it: skyarch's daemon counts, this only shows it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Orientation, glib};
use skyarch_system::Error;
use skyarch_system::desktop::{Change, Desktop, Display, Displays, Night, Side, WARMTH, When};
use skyarch_system::light::Light;
use skyarch_ui::{self as ui, Dialog, Row, Select, Toasts, Tone, Variant};

use crate::pieces::{
    Following, Percent, Place, Rows, Switch, Warning, away, forget_button, keep, light_row, tried,
    window_of,
};

/// The page. Keep it for as long as its [`root`](Self::root) is shown.
#[derive(Debug)]
pub struct DisplayPage {
    root: gtk::Box,
    place: Place,
    toasts: Toasts,
    desktop: RefCell<Option<Desktop>>,
    now: RefCell<Displays>,
    /// Of the file that keeps what was chosen.
    warning: Warning,
    displays: Rows<Shown>,
    forget: gtk::Button,
    /// Asks whether to keep what is tried.
    asking: RefCell<Option<Rc<Asking>>>,
    night: NightLight,
    following: RefCell<Vec<Following>>,
}

/// What is shown of one display.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    display: Display,
    /// The one it stands beside, by connector and title, and where.
    beside: Option<(String, String)>,
    side: Option<Side>,
    /// Whether there are others.
    several: bool,
}

const SIDES: [(&str, &str, Side); 4] = [
    ("right", "Right of", Side::Right),
    ("left", "Left of", Side::Left),
    ("above", "Above", Side::Above),
    ("below", "Below", Side::Below),
];
const MIRROR: &str = "mirror";

impl DisplayPage {
    pub fn new(toasts: &Toasts) -> Rc<DisplayPage> {
        let root = gtk::Box::new(Orientation::Vertical, 12);
        let page = gtk::Box::new(Orientation::Vertical, 12);
        let displays = Rows::of(gtk::Box::new(Orientation::Vertical, 12));
        let warning = Warning::default();
        page.append(warning.root());
        page.append(displays.list());
        let place = Place::new(&page);
        let this = Rc::new_cyclic(|this| {
            let night = NightLight::new(this);
            page.append(&ui::heading("Night light"));
            page.append(night.problem.root());
            page.append(&night.list);
            let asked: std::rc::Weak<DisplayPage> = this.clone();
            let forget = forget_button("the displays", move || {
                if let Some(this) = asked.upgrade() {
                    this.ask(Desktop::forget_displays);
                }
            });
            page.append(&forget);
            DisplayPage {
                root,
                place,
                toasts: toasts.clone(),
                desktop: RefCell::default(),
                now: RefCell::default(),
                warning,
                displays,
                forget,
                asking: RefCell::default(),
                night,
                following: RefCell::default(),
            }
        });
        let bright = light_row(
            &this.root,
            toasts,
            ("Brightness", "lucide-sun-symbolic"),
            Light::screen,
        );
        this.root.append(this.place.root());

        this.following.borrow_mut().push(bright);
        this.place.connect_again(&this, DisplayPage::follow);
        this.follow();
        this
    }

    /// Follows the daemon from now on.
    fn follow(self: &Rc<Self>) {
        let page = Rc::downgrade(self);
        let heard = keep(async move {
            let opened = away(|| Desktop::session().map(|d| (d.watch_displays(), d))).await;
            let Some(Ok((heard, desktop))) = opened else {
                if let (Some(this), Some(Err(error))) = (page.upgrade(), opened) {
                    this.missing(&error);
                }
                return;
            };
            if let Some(this) = page.upgrade() {
                *this.desktop.borrow_mut() = Some(desktop);
            }
            while let Ok(now) = heard.recv().await {
                let Some(this) = page.upgrade() else { return };
                match now {
                    Ok((displays, night)) => this.show(displays, &night),
                    Err(error) => this.missing(&error),
                }
            }
        });
        let mut following = self.following.borrow_mut();
        // The first is about the brightness.
        following.truncate(1);
        following.push(heard);
    }

    pub fn root(&self) -> &gtk::Widget {
        self.root.upcast_ref()
    }

    /// Without the daemon nobody could keep what is being tried: it goes back by itself, however the
    /// daemon ended.
    fn missing(&self, error: &Error) {
        // Taken first, so that closing asks nothing of the daemon.
        if let Some(asking) = self.asking.take() {
            asking.dialog.close();
            self.toasts
                .show("The display goes back to how it was.", Tone::Plain);
        }
        self.place.show_error("lucide-monitor-symbolic", error);
    }

    fn show(self: &Rc<Self>, now: Displays, night: &Night) {
        let shown = now.displays.iter().map(|display| {
            let name = &display.now.name;
            Shown {
                display: display.clone(),
                beside: now
                    .before(name)
                    .map(|before| (before.now.name.clone(), before.title.clone())),
                side: now.side(name),
                several: now.displays.len() > 1,
            }
        });
        self.displays
            .show(shown.collect(), |shown| self.display(shown));
        self.night.show(night);
        self.warning.show(&now.problem);
        self.forget.set_visible(now.kept);
        self.ask_to_keep(now.trying);
        *self.now.borrow_mut() = now;
        self.place.show_page();
    }

    /// The part of the page about one display.
    fn display(self: &Rc<Self>, shown: &Shown) -> gtk::Widget {
        let (display, now) = (&shown.display, &shown.display.now);
        let part = gtk::Box::new(Orientation::Vertical, 12);
        part.append(&ui::heading(&display.title));
        let list = ui::list();
        part.append(&list);
        let change = {
            let (this, name) = (Rc::downgrade(self), now.name.clone());
            move |change: Change| {
                if let Some(this) = this.upgrade() {
                    this.attempt(&name, change);
                }
            }
        };

        if shown.several {
            let asked = change.clone();
            let switch = Switch::new(move |on| asked(Change::On(on)));
            switch.show(now.on);
            ui::speak(switch.widget(), &format!("Use {}", display.title));
            let detail = match (now.on, display.modes.is_empty()) {
                (true, _) => now.name.clone(),
                (false, false) => "Off".into(),
                // Hyprland doesn't say.
                (false, true) => "Off, or not plugged in".into(),
            };
            let row = Row::new("Use this display", &detail)
                .with_icon("lucide-monitor-symbolic")
                .with(switch.widget());
            list.append(row.root());
        }
        if !now.on {
            return part.upcast();
        }

        let row = |name: &str, detail: &str, choices: &[(String, String)], chosen: &str| {
            let select = Select::new(&format!("{name}, {}", display.title));
            select.set_choices(choices);
            select.choose(Some(chosen));
            list.append(Row::new(name, detail).with(select.root()).root());
            select
        };
        if let Some((source, title)) = &shown.beside {
            let mut choices: Vec<(String, String)> = SIDES
                .iter()
                .map(|(id, words, _)| ((*id).into(), format!("{words} {title}")))
                .collect();
            choices.push((MIRROR.into(), format!("Same picture as {title}")));
            let side = |id: &str| SIDES.iter().find(|side| side.0 == id).map(|side| side.2);
            let chosen = SIDES.iter().find(|one| Some(one.2) == shown.side);
            let chosen = chosen.map_or(MIRROR, |(id, ..)| id);
            let (asked, source) = (change.clone(), source.clone());
            row("Position", "", &choices, chosen).connect_chosen(move |id| {
                asked(side(id).map_or_else(|| Change::Mirror(source.clone()), Change::Side));
            });
        }

        let size = |(width, height): (u32, u32)| format!("{width} × {height}");
        let sizes = display.sizes();
        let choices: Vec<_> = sizes.iter().map(|one| (size(*one), size(*one))).collect();
        let asked = change.clone();
        row(
            "Resolution",
            "",
            &choices,
            &size((now.mode.width, now.mode.height)),
        )
        .connect_chosen(move |id| {
            if let Some(chosen) = sizes.iter().find(|one| size(**one) == id) {
                asked(Change::Size(*chosen));
            }
        });

        let rates = display.rates();
        let hertz = |rate: f64| format!("{} Hz", short(rate));
        let choices: Vec<_> = rates.iter().map(|r| (r.to_string(), hertz(*r))).collect();
        let chosen = rates
            .iter()
            .find(|rate| (*rate - now.mode.refresh).abs() < 0.02)
            .map_or_else(String::new, f64::to_string);
        let asked = change.clone();
        row("Refresh rate", "", &choices, &chosen).connect_chosen(move |id| {
            if let Ok(rate) = id.parse() {
                asked(Change::Refresh(rate));
            }
        });

        let mut scales = now.mode.scales();
        if !scales.iter().any(|scale| (scale - now.scale).abs() < 0.01) {
            scales.push(now.scale);
            scales.sort_by(f64::total_cmp);
        }
        let percent = |scale: f64| format!("{} %", (scale * 100.0).round());
        let choices: Vec<_> = scales.iter().map(|s| (percent(*s), percent(*s))).collect();
        let asked = change.clone();
        row(
            "Scale",
            "How large text and everything else is",
            &choices,
            &percent(now.scale),
        )
        .connect_chosen(move |id| {
            if let Some(scale) = scales.iter().find(|scale| percent(**scale) == id) {
                asked(Change::Scale(*scale));
            }
        });

        // Mirrored ones only come from a config, and stay so.
        let flipped = now.turn & 4;
        let choices = [
            "Upright",
            "Quarter turn",
            "Upside down",
            "Three quarter turn",
        ];
        let choices: Vec<(String, String)> = choices
            .iter()
            .enumerate()
            .map(|(turn, words)| (turn.to_string(), (*words).into()))
            .collect();
        let asked = change;
        row("Turned", "", &choices, &(now.turn & 3).to_string()).connect_chosen(move |id| {
            if let Ok(turn) = id.parse::<u8>() {
                asked(Change::Turn(turn | flipped));
            }
        });
        part.upcast()
    }

    fn attempt(self: &Rc<Self>, name: &str, change: Change) {
        let layouts = self.now.borrow().with(name, change);
        self.ask(move |desktop| desktop.try_displays(&layouts).map(drop));
    }

    /// Asks the daemon; what it refused isn't shown as if it was done.
    fn ask(self: &Rc<Self>, work: impl FnOnce(&Desktop) -> Result<(), Error> + Send + 'static) {
        let Some(desktop) = self.desktop.borrow().clone() else {
            return;
        };
        let this = self.clone();
        glib::spawn_future_local(async move {
            let again = desktop.clone();
            if tried(this.toasts.clone(), move || work(&desktop)).await {
                return;
            }
            let now = away(move || Ok::<_, Error>((again.displays()?, again.night()?))).await;
            if let Some(Ok((displays, night))) = now {
                this.displays.doubt();
                this.show(displays, &night);
            }
        });
    }

    /// Opens the question while something is tried, and closes it when nothing is anymore.
    fn ask_to_keep(self: &Rc<Self>, left: Option<u32>) {
        let Some(left) = left else {
            if let Some(asking) = self.asking.take() {
                asking.dialog.close();
            }
            return;
        };
        if let Some(asking) = self.asking.borrow().as_ref() {
            asking.count(left);
            return;
        }
        let Some(window) = window_of(&self.root) else {
            return;
        };
        let asking = Asking::new(self, &window);
        asking.count(left);
        *self.asking.borrow_mut() = Some(asking);
    }
}

/// `59.95`, `60`.
fn short(rate: f64) -> String {
    let text = format!("{rate:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The question whether to keep the displays as they are tried.
#[derive(Debug)]
struct Asking {
    dialog: Dialog,
    words: gtk::Label,
    counting: RefCell<Option<Following>>,
}

impl Asking {
    fn new(page: &Rc<DisplayPage>, window: &gtk::Window) -> Rc<Asking> {
        let dialog = Dialog::new(window, "Keep the display like this?", "");
        let words = ui::muted("");
        dialog.body().append(&words);
        let back = dialog.add_cancel("Go back");
        let keep = dialog.add_action("Keep", Variant::Solid);
        let this = Rc::downgrade(page);
        keep.connect_clicked(move |_| {
            // Taken first, so that closing doesn't mean no.
            if let Some(this) = this.upgrade()
                && let Some(asking) = this.asking.take()
            {
                asking.dialog.close();
                this.ask(|desktop| desktop.keep());
            }
        });
        let this = Rc::downgrade(page);
        dialog.window().connect_close_request(move |_| {
            if let Some(this) = this.upgrade()
                && this.asking.take().is_some()
            {
                this.ask(|desktop| desktop.revert());
            }
            glib::Propagation::Proceed
        });
        dialog.present();
        // Enter by mistake changes nothing for good.
        back.grab_focus();
        Rc::new(Asking {
            dialog,
            words,
            counting: RefCell::default(),
        })
    }

    /// Counts down from `left` seconds.
    fn count(&self, left: u32) {
        let words = self.words.clone();
        let say = move |left: u32| {
            let unit = if left == 1 { "second" } else { "seconds" };
            words.set_text(&format!("It goes back by itself in {left} {unit}."));
        };
        say(left);
        *self.counting.borrow_mut() = Some(keep(async move {
            for left in (0..left).rev() {
                glib::timeout_future_seconds(1).await;
                say(left);
            }
        }));
    }
}

/// When the light is warm, and how much.
#[derive(Debug)]
struct NightLight {
    list: gtk::Box,
    problem: Warning,
    row: Row,
    when: Select,
    warmth: Rc<Percent>,
    warmth_row: gtk::Box,
    now: Rc<Cell<(When, u32)>>,
}

const WHEN: [(&str, &str, When); 3] = [
    ("off", "Off", When::Off),
    ("night", "Sunset to sunrise", When::Night),
    ("on", "Always", When::On),
];

impl NightLight {
    fn new(page: &std::rc::Weak<DisplayPage>) -> NightLight {
        let now = Rc::new(Cell::new((When::Off, *WARMTH.end())));
        let when = Select::new("Night light");
        when.set_choices(&WHEN.map(|(id, words, _)| (id, words)));
        let (this, chosen) = (page.clone(), now.clone());
        when.connect_chosen(move |id| {
            let when = WHEN.iter().find(|one| one.0 == id).map(|one| one.2);
            if let (Some(this), Some(when)) = (this.upgrade(), when) {
                let (_, warmth) = chosen.get();
                chosen.set((when, warmth));
                this.ask(move |desktop| desktop.set_night(when, warmth));
            }
        });
        let row = Row::new("Warmer light", "")
            .with_icon("lucide-moon-symbolic")
            .with(when.root());
        let (this, moved) = (page.clone(), now.clone());
        let warmth = Percent::new("Warmth", 0, move |to, _| {
            let kelvin = kelvin(to);
            let when = moved.get().0;
            moved.set((when, kelvin));
            let page = this.upgrade();
            let asked = page.and_then(|page| {
                let desktop = page.desktop.borrow().clone()?;
                Some((page.toasts.clone(), desktop))
            });
            async move {
                let Some((toasts, desktop)) = asked else {
                    return false;
                };
                tried(toasts, move || desktop.set_night(when, kelvin)).await
            }
        });
        let warmth_row = Row::new("Warmth", "").with(warmth.root()).root().clone();
        let list = ui::list();
        list.append(row.root());
        list.append(&warmth_row);
        NightLight {
            list,
            problem: Warning::default(),
            row,
            when,
            warmth,
            warmth_row,
            now,
        }
    }

    fn show(&self, night: &Night) {
        self.now.set((night.when, night.warmth));
        let id = WHEN.iter().find(|one| one.2 == night.when).map(|one| one.0);
        self.when.choose(id);
        self.row.set_detail(&match (night.when, &night.place) {
            (When::Night, Some(place)) => format!("From sunset to sunrise in {place}"),
            (When::Night, None) => {
                "The time zone names no city, so it isn't known when the sun sets".into()
            }
            _ => "Less blue light, easier on the eyes in the evening".into(),
        });
        self.warmth_row.set_visible(night.when != When::Off);
        self.warmth.show(percent(night.warmth));
        self.problem.show(&night.problem);
    }
}

/// How warm in Kelvin: 100 % is the warmest.
fn kelvin(percent: u32) -> u32 {
    let (warmest, least) = (*WARMTH.start(), *WARMTH.end());
    least - (least - warmest) * percent.min(100) / 100
}

fn percent(kelvin: u32) -> u32 {
    let (warmest, least) = (*WARMTH.start(), *WARMTH.end());
    ((least - kelvin.clamp(warmest, least)) * 100).div_ceil(least - warmest)
}
