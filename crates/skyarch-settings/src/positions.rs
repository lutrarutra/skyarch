//! How a model is told to click: in thousandths of the screen or in the pixels of its picture. A button in the model's
//! row, on the pages "API models" and "Local model", opens it.
//!
//! What skyarch knows of the model holds by itself (`skyarch_models::positions`): what a check here found, or its makers'
//! tests. The person may choose otherwise, and have the model checked.

use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{Orientation, glib};
use skyarch_system::Error;
use skyarch_system::agents::{Agents, Checked, Found, Positions, ServiceModel, Unit};
use skyarch_ui::{self as ui, Dialog, RadioCards, Variant};

use crate::pieces::{Warning, away, persons, window_of};

const ICON: &str = "lucide-mouse-symbolic";
const AUTOMATIC: &str = "automatic";

/// The button in the row of `model`, which is on this computer or `here` is false; `changed` runs after each change.
/// One that sees no pictures never clicks on one, and has none.
pub(crate) fn button(
    model: &ServiceModel,
    here: bool,
    agents: &Arc<dyn Agents>,
    changed: impl Fn() + 'static,
) -> gtk::Button {
    let button = ui::icon_button(ICON, &format!("How {} clicks", model.shown()));
    button.set_visible(model.vision != Some(false));
    let (model, agents, changed) = (model.clone(), agents.clone(), Rc::new(changed));
    button.connect_clicked(move |button| {
        if let Some(parent) = window_of(button) {
            open(&parent, &model, here, &agents, changed.clone());
        }
    });
    button
}

struct Asking {
    name: String,
    here: bool,
    agents: Arc<dyn Agents>,
    changed: Rc<dyn Fn()>,
    /// Where the cards are: their words change with what is known.
    place: gtk::Box,
    last: gtk::Label,
    wrong: Warning,
    check: gtk::Button,
}

fn open(
    parent: &gtk::Window,
    model: &ServiceModel,
    here: bool,
    agents: &Arc<dyn Agents>,
    changed: Rc<dyn Fn()>,
) {
    let dialog = persons(Dialog::new(
        parent,
        &format!("How {} clicks", model.shown()),
        "On a picture of the screen, a model tells skyarch where to click in the numbers it learned. Asked for \
         others, it clicks beside everything.",
    ));
    let place = gtk::Box::new(Orientation::Vertical, 0);
    let last = ui::muted("");
    let wrong = Warning::default();
    dialog.body().append(&place);
    dialog.body().append(&last);
    dialog.body().append(wrong.root());
    let check = dialog.add_action("Check now", Variant::Outline);
    let done = dialog.add_action("Done", Variant::Solid);
    let window = dialog.window().downgrade();
    done.connect_clicked(move |_| {
        if let Some(window) = window.upgrade() {
            window.close();
        }
    });
    let asking = Rc::new(Asking {
        name: model.name.clone(),
        here,
        agents: agents.clone(),
        changed,
        place,
        last,
        wrong,
        check: check.clone(),
    });
    asking.show(&model.positions);
    // The button has it for as long as the dialog is there.
    check.connect_clicked(move |_| {
        asking.wait(|agents, name| agents.check_positions(name));
    });
    dialog.present();
}

impl Asking {
    fn show(self: &Rc<Self>, known: &Positions) {
        let cards = RadioCards::new("What it gives", Orientation::Vertical);
        cards.add(AUTOMATIC, "Automatic", &automatic(known), "");
        let thousandths = "0 to 1000 across and down, whatever its size";
        cards.add(Unit::Thousandths.as_str(), "Thousandths", thousandths, "");
        let pixels = "Those of the picture it is sent";
        cards.add(Unit::Pixels.as_str(), "Pixels", pixels, "");
        cards.choose(Some(match known.is_chosen() {
            true => known.used.as_str(),
            false => AUTOMATIC,
        }));
        let this = Rc::downgrade(self);
        cards.connect_chosen(move |id| {
            let unit = [Unit::Thousandths, Unit::Pixels];
            let unit = unit.into_iter().find(|unit| unit.as_str() == id);
            if let Some(this) = this.upgrade() {
                this.wait(move |agents, name| agents.set_positions(name, unit));
            }
        });
        ui::clear(&self.place);
        self.place.append(cards.root());
        self.last.set_text(&about_check(known, self.here));
    }

    /// Asks the daemon for something, and shows what is so then.
    fn wait(
        self: &Rc<Self>,
        work: impl FnOnce(&dyn Agents, &str) -> Result<(), Error> + Send + 'static,
    ) {
        self.wrong.show("");
        ui::set_busy(&self.check, true);
        self.place.set_sensitive(false);
        let (agents, name) = (self.agents.clone(), self.name.clone());
        let this = self.clone();
        glib::spawn_future_local(async move {
            let done = away(move || {
                let worked = work(&*agents, &name);
                let services = agents.services().unwrap_or_default();
                let mut models = services.into_iter().flat_map(|service| service.models);
                (worked, models.find(|model| model.name == name))
            });
            let Some((worked, model)) = done.await else {
                return;
            };
            ui::set_busy(&this.check, false);
            this.place.set_sensitive(true);
            if let Some(model) = model {
                this.show(&model.positions);
            }
            if let Err(error) = worked {
                this.wrong.show(&error.to_string());
            }
            (this.changed)();
        });
    }
}

fn named(unit: Unit) -> &'static str {
    match unit {
        Unit::Thousandths => "Thousandths",
        Unit::Pixels => "Pixels",
    }
}

/// What holds without a choice of the person's, and why.
fn automatic(known: &Positions) -> String {
    let unit = named(known.automatic);
    match (known.found, &known.tested, known.automatic) {
        (Some(Found::Thousandths | Found::Pixels), ..) => {
            format!("{unit}, as the check of it found")
        }
        // As its service runs it, which nobody else knows.
        (_, Some(precision), _) if precision == "API" => {
            format!("{unit}, as skyarch's makers tested it")
        }
        (_, Some(precision), _) => {
            format!("{unit}, as skyarch's makers tested it ({precision})")
        }
        (Some(Found::Either), ..) => format!("{unit}; the check found that it can do both"),
        (_, None, Unit::Pixels) => format!("{unit}, as all models of its maker"),
        (_, None, Unit::Thousandths) => {
            format!("{unit}, as most models; this one isn't tested yet")
        }
    }
}

/// What the last check came to, or what one does.
fn about_check(known: &Positions, here: bool) -> String {
    if let Some(Checked {
        thousandths,
        pixels,
        of,
        untold,
    }) = known.checked
    {
        let mut hit = format!(
            "The last check: of {of} places it hit {thousandths} in thousandths, and {pixels} in pixels."
        );
        if let Some((thousandths, pixels)) = untold {
            let own = format!(
                " Left to itself, it gave thousandths {thousandths} times, and pixels {pixels} times."
            );
            hit.push_str(&own);
        }
        return match known.found {
            Some(Found::Unclear) => {
                format!("{hit} That is too close to tell, or it clicks badly either way.")
            }
            _ => hit,
        };
    }
    let cost = match here {
        true => "It is loaded for that, which may take a few minutes.",
        false => "That is up to 36 small requests, which its service may charge for.",
    };
    format!("A check has it click known places on made-up screens. {cost}")
}

#[cfg(test)]
mod tests {
    use skyarch_system::agents::UnitBy;

    use super::*;

    #[test]
    fn why_it_holds_is_said() {
        let mut known = Positions::default();
        let guess = "Thousandths, as most models; this one isn't tested yet";
        assert_eq!(automatic(&known), guess);
        known.tested = Some("UD-Q4_K_M".into());
        let tested = "Thousandths, as skyarch's makers tested it (UD-Q4_K_M)";
        assert_eq!(automatic(&known), tested);
        // What the person chose changes nothing about what would hold.
        (known.used, known.by) = (Unit::Pixels, UnitBy::Person);
        assert_eq!(automatic(&known), tested);
        // A check that can't tell leaves it.
        known.found = Some(Found::Unclear);
        assert_eq!(automatic(&known), tested);
        (known.found, known.automatic) = (Some(Found::Pixels), Unit::Pixels);
        assert_eq!(automatic(&known), "Pixels, as the check of it found");
    }

    #[test]
    fn what_a_check_costs_is_said_before_it() {
        let mut known = Positions::default();
        assert!(about_check(&known, false).contains("charge"));
        assert!(!about_check(&known, true).contains("charge"));
        known.checked = Some(Checked {
            thousandths: 1,
            pixels: 2,
            of: 12,
            untold: None,
        });
        known.found = Some(Found::Unclear);
        assert!(about_check(&known, false).contains("too close to tell"));
    }
}
