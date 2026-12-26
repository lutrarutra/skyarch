//! The page on NVIDIA's driver, for a computer with such a card and without its driver (docs/nvidia.md). What there is to say
//! comes from `skyarch_setup::first::Driver`; the daemon installs it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{Label, gio, glib};
use skyarch_setup::first::Driver;
use skyarch_setup::system;
use skyarch_system::agents::said;
use skyarch_system::driver::{self, Program};
use skyarch_ui::{self as ui, Row, Variant};

use super::frame::page;
use crate::later::{Say, later};

/// Said on the kernel's line by the way back in the boot menu, and by hand.
const WITHOUT: &str = "module_blacklist=nvidia";
/// systemd-boot says there who it is; its menu is the one with an entry for the way back.
const LOADER: &str = "/sys/firmware/efi/efivars/LoaderInfo-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f";

pub struct Graphics {
    root: gtk::Box,
    driver: Arc<dyn driver::Driver>,
    /// What the page is about, in a sentence or two.
    about: Label,
    list: gtk::Box,
    row: Row,
    install: gtk::Button,
    stop: gtk::Button,
    bar: gtk::ProgressBar,
    wrong: Label,
    restart: gtk::Button,
    /// What to do when the screen stays black.
    back: Label,
    busy: Cell<bool>,
    say: Say,
    /// The driver came, or went.
    changed: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Graphics {
    pub fn new(driver: Arc<dyn driver::Driver>, say: &Say) -> Rc<Graphics> {
        let root = page("Your NVIDIA card", "");
        let about = ui::muted("");
        root.append(&about);

        let install = ui::button("Install", Variant::Solid);
        ui::dress(&install, Variant::Solid, ui::Size::Small);
        ui::speak(&install, "Install NVIDIA's driver");
        let stop = ui::button("Stop", Variant::Outline);
        ui::dress(&stop, Variant::Outline, ui::Size::Small);
        ui::speak(&stop, "Stop installing NVIDIA's driver");
        let bar = ui::progress("How far the driver is");
        let wrong = ui::muted("");
        wrong.add_css_class("ui-error");
        let row = Row::new("NVIDIA's driver", "")
            .with_icon("lucide-monitor-symbolic")
            .with(&install)
            .with(&stop)
            .under(&bar)
            .under(&wrong);
        let list = ui::list();
        list.append(row.root());
        root.append(&list);

        let restart = ui::button("Restart now", Variant::Solid);
        restart.set_halign(gtk::Align::Start);
        root.append(&restart);
        let back = ui::muted("");
        back.set_selectable(true);
        root.append(&back);

        let graphics = Rc::new(Graphics {
            root,
            driver,
            about,
            list,
            row,
            install,
            stop,
            bar,
            wrong,
            restart,
            back,
            busy: Cell::default(),
            say: say.clone(),
            changed: RefCell::default(),
        });
        let act = |button: &gtk::Button, act: fn(&Rc<Graphics>)| {
            let this = Rc::downgrade(&graphics);
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    act(&this);
                }
            });
        };
        act(&graphics.install, Graphics::install);
        act(&graphics.stop, Graphics::stop);
        act(&graphics.restart, Graphics::restart);
        graphics
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Calls `act` when the driver may have come or gone.
    pub fn connect_changed(&self, act: impl Fn() + 'static) {
        *self.changed.borrow_mut() = Some(Rc::new(act));
    }

    pub fn is_busy(&self) -> bool {
        self.busy.get()
    }

    /// Follows the daemon. Only for a computer that the driver is offered on.
    pub fn follow(self: &Rc<Self>) {
        let (this, driver) = (Rc::downgrade(self), self.driver.clone());
        glib::spawn_future_local(async move {
            let Ok(Ok(told)) = gio::spawn_blocking(move || driver.follow()).await else {
                return;
            };
            while let Ok(told) = told.recv().await {
                let Some(this) = this.upgrade() else { return };
                this.told(told.as_ref());
            }
        });
    }

    /// Says how it stands.
    pub fn show(&self, driver: Driver) {
        let without = without_it();
        self.about.set_text(match driver {
            Driver::Offered => {
                "It works already, and is faster with NVIDIA's own driver. skyarch's support for it is new and little \
                 tested. The computer has to restart after it."
            }
            Driver::Restart if without => {
                "skyarch was started without NVIDIA's driver this time. The next start uses it again. To take it off \
                 this computer, type this in a terminal: sudo pacman -Rc nvidia-utils"
            }
            Driver::Restart => "NVIDIA's driver is installed. It is used once the computer has restarted.",
            Driver::TooOld => {
                "Arch Linux has no NVIDIA driver for a card of this age any more. It works with the free one, nouveau, \
                 which is here already: there is nothing to do."
            }
            Driver::OtherKernel => {
                "NVIDIA's driver isn't offered here, as this computer has another kernel than Arch's usual ones. The card \
                 works with the free one, nouveau."
            }
            Driver::Settled => {
                "There is nothing to do: this computer has no NVIDIA card, or has its driver."
            }
        });
        self.list.set_visible(driver == Driver::Offered);
        self.restart.set_visible(driver == Driver::Restart);
        let back = matches!(driver, Driver::Offered) || (driver == Driver::Restart && !without);
        self.back.set_visible(back);
        self.back.set_text(way_back(has_entry()));
    }

    /// The daemon's word; None while it can't be asked.
    pub fn told(&self, program: Option<&Program>) {
        let busy = program.and_then(|program| program.busy.as_ref());
        self.busy.set(busy.is_some());
        let detail = match (program, busy) {
            (_, Some(busy)) if busy.about.is_empty() => busy.words.clone(),
            (_, Some(busy)) => format!("{}. {}", busy.words, busy.about),
            (Some(program), None) if program.offered => match program.download {
                Some(bytes) => format!("{} to download.", glib::format_size(bytes)),
                None => String::new(),
            },
            (Some(_), None) => "It can't be had right now. Try again later.".to_owned(),
            (None, None) => "The skyarch daemon doesn't answer.".to_owned(),
        };
        self.row.set_name(match busy {
            Some(_) => "Installing NVIDIA's driver",
            None => "NVIDIA's driver",
        });
        self.row.set_detail(&detail);
        let offered = program.is_some_and(|program| program.offered);
        self.install.set_visible(busy.is_none() && offered);
        ui::set_busy(&self.install, false);
        self.stop.set_visible(busy.is_some_and(|busy| busy.stops));
        self.stop.set_sensitive(true);
        self.bar.set_visible(busy.is_some());
        match busy.and_then(|busy| busy.percent) {
            Some(percent) => self.bar.set_fraction(f64::from(percent) / 100.0),
            None => self.bar.pulse(),
        }
        let ended = program.and_then(|program| program.ended.as_ref());
        let why = ended.map(|ended| said(&ended.why)).unwrap_or_default();
        self.wrong.set_visible(busy.is_none() && !why.is_empty());
        self.wrong.set_text(&why);
        if ended.is_some_and(|ended| ended.ok) {
            // The page has no row any more then.
            if !why.is_empty() {
                (self.say)(&why, false);
            }
            let changed = self.changed.borrow().clone();
            if let Some(changed) = changed {
                changed();
            }
        }
    }

    fn install(self: &Rc<Self>) {
        ui::set_busy(&self.install, true);
        self.wrong.set_visible(false);
        let (this, driver) = (Rc::downgrade(self), self.driver.clone());
        later(
            move || driver.install().map_err(|e| e.to_string()),
            move |begun| {
                if let (Some(this), Err(e)) = (this.upgrade(), begun) {
                    ui::set_busy(&this.install, false);
                    (this.say)(&e, true);
                }
            },
        );
    }

    fn stop(self: &Rc<Self>) {
        self.stop.set_sensitive(false);
        let (say, driver) = (self.say.clone(), self.driver.clone());
        later(
            move || driver.stop().map_err(|e| e.to_string()),
            move |stopped| {
                if let Err(e) = stopped {
                    say(&e, true);
                }
            },
        );
    }

    fn restart(self: &Rc<Self>) {
        ui::set_busy(&self.restart, true);
        let this = Rc::downgrade(self);
        later(system::restart, move |restarted| {
            let Some(this) = this.upgrade() else { return };
            ui::set_busy(&this.restart, false);
            if let Err(e) = restarted {
                (this.say)(&format!("Restarting didn't work: {e}"), true);
            }
        });
    }
}

/// What to do when the screen stays black, where the boot menu has an entry for it and where not.
pub fn way_back(entry: bool) -> &'static str {
    match entry {
        true => {
            "If the screen stays black after it: turn the computer off and on, hold the space bar until a menu comes, and \
             choose the line that ends in “without NVIDIA's driver”."
        }
        false => {
            "If the screen stays black after it: turn the computer off and on, press E in the boot menu, add \
             module_blacklist=nvidia to the end of the line that starts with linux or options, and start with that."
        }
    }
}

/// Whether this computer was started the way back.
fn without_it() -> bool {
    std::fs::read_to_string("/proc/cmdline")
        .is_ok_and(|line| line.split_ascii_whitespace().any(|word| word == WITHOUT))
}

/// In the gallery it is a PC that the installer set up.
fn has_entry() -> bool {
    cfg!(test) || std::fs::read(LOADER).is_ok_and(|told| is_systemd_boot(&told))
}

/// `told` is the variable's flags, and its text as UTF-16.
fn is_systemd_boot(told: &[u8]) -> bool {
    let text: Vec<u8> = told.iter().skip(4).step_by(2).copied().collect();
    text.starts_with(b"systemd-boot")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_boot_loader_says_who_it_is() {
        let told = |name: &str| -> Vec<u8> {
            let text = name.encode_utf16().flat_map(u16::to_le_bytes);
            [6, 0, 0, 0].into_iter().chain(text).collect()
        };
        assert!(is_systemd_boot(&told("systemd-boot 260.1-1-arch")));
        assert!(!is_systemd_boot(&told("GRUB 2.14")));
        assert!(!is_systemd_boot(&[]));
    }
}
