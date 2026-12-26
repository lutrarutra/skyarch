//! *Install skyarch*: the window of the live medium. It asks everything before anything is written,
//! and `skyarch-installd` does the rest (`ai.skyarch.Install1`). What the answers have to be and
//! which page comes next is `skyarch_setup::install`'s to say.
//!
//! The service has the last word before a disk is erased: Super+Y, held on a real keyboard, which
//! it reads itself. Here that is shown, and can be cancelled; there is no button that stands in for
//! the keys.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Label, Orientation, glib};
use skyarch_hypr::{Instance, lua_string};
use skyarch_nvidia::Card;
use skyarch_settings::network::NetworkList;
use skyarch_setup::install::{
    Answers, Disk, InstallPage, Place, STAGES, Way, host_problem, made, said, stage, suggested,
    user_problem,
};
use skyarch_setup::install1::{Confirm, Install1, State, Status, Told};
use skyarch_setup::system;
use skyarch_system::regions::{self, Keyboard, Language, Xkb, Zone};
use skyarch_ui::{self as ui, Field, RadioCards, Ring, Row, Select, Tone, Variant};

use super::frame::{Act, Frame, keys, page};
use super::graphics::way_back;
use super::notice;
use super::passwords::Passwords;
use crate::later::later;

/// Said before anything is changed, where Windows stays.
const WINDOWS: &str = "Windows stays on this computer. skyarch needs Secure Boot off, and Windows may then ask for \
                       its BitLocker recovery key at its next start. Have the key at hand before you go on: \
                       aka.ms/myrecoverykey shows it.";

/// What comes after an install beside another system.
const BESIDE: &str = "At the start a menu lets you choose between skyarch and the other system. If the other one starts \
                      without asking, as after a large Windows update, choose skyarch in the computer's own start menu \
                      (often F12, F11 or Esc), or put \u{201c}Linux Boot Manager\u{201d} first in its settings.";

/// How many of the installer's lines the details keep.
const LINES: usize = 200;

/// The lists the system has.
#[derive(Default)]
pub struct Lists {
    pub languages: Vec<Language>,
    pub keyboards: Vec<Keyboard>,
    pub zones: Vec<Zone>,
    /// The layout and variant in use.
    pub running: Option<(String, String)>,
    /// The time zone in use, if somebody has set one.
    pub zone: Option<String>,
}

impl Lists {
    /// Reads them; not for the main loop, since the medium may be slow.
    fn read() -> Lists {
        let running = Instance::find()
            .and_then(|hyprland| hyprland.keyboard_layout())
            .ok();
        let zones = regions::zones();
        Lists {
            languages: regions::languages(),
            keyboards: regions::keyboards(),
            zone: regions::zone_set(&zones).map(|zone| zone.id.clone()),
            zones,
            running: running.map(|now| (now.layout, now.variant)),
        }
    }
}

/// What *Progress* shows, each of them made again only when it changes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Scene {
    /// None until the service says what the keys are for.
    Keys(Option<Box<Confirm>>),
    Stage(usize),
    Failed(usize),
}

pub struct Install {
    frame: Rc<Frame>,
    service: Install1,
    /// Whether there is a service to install with.
    here: Cell<bool>,
    way: RefCell<Way>,
    /// The page last drawn.
    drawn: Cell<Option<InstallPage>>,
    answers: RefCell<Answers>,
    /// Of NVIDIA's, if there is one.
    card: Cell<Card>,
    /// On the last page, what to do when the screen stays black with its driver.
    back_from_nvidia: gtk::Label,
    lists: RefCell<Lists>,
    status: RefCell<Status>,
    absent: gtk::Box,
    /// The box to tick before anything is asked.
    agreed: gtk::CheckButton,
    language: Select,
    keyboard: Select,
    keyboard_field: Field,
    /// Where the person tries it. Emptied with the page: some of a password may be in it.
    attempt: gtk::Entry,
    /// The person chose a keyboard, or a time zone: a language chosen later doesn't change it.
    chose_keyboard: Cell<bool>,
    chose_zone: Cell<bool>,
    /// Kept for as long as it shows: it follows the system.
    networks: Rc<NetworkList>,
    online: Cell<bool>,
    disks: gtk::Box,
    look_again: gtk::Button,
    /// All of them, as last read.
    all: RefCell<Vec<Disk>>,
    /// Where on the disk chosen: made anew for each disk.
    places: gtk::Box,
    windows: gtk::Box,
    /// What the last page says after an install beside another system.
    beside: Label,
    /// The disk page was just come to, and the keyboard goes to the first disk once they are there.
    awaits_disks: Cell<bool>,
    encrypt: gtk::Switch,
    user: (gtk::Entry, Field),
    host: (gtk::Entry, Field),
    passwords: Rc<Passwords>,
    /// Where the passwords are asked for: with the name, and in the review when one is missing there.
    with_name: gtk::Box,
    zone: Select,
    zone_field: Field,
    review: gtk::Box,
    /// The disk's name, typed.
    erase: gtk::Entry,
    scene: RefCell<Option<Scene>>,
    progress: gtk::Box,
    /// The stage under way, which has the newest line under its name.
    now: RefCell<Option<Row>>,
    ring: Ring,
    /// What to do with the keys, in words, for as long as they aren't or are held.
    held: Label,
    details: gtk::Box,
    lines: RefCell<VecDeque<String>>,
    lines_label: Label,
}

impl Install {
    pub fn new(app: &Application, service: &Install1) -> Rc<Install> {
        let install = Install::with(app, service);
        install.read();
        install
    }

    /// The window as it is before anything was read.
    fn with(app: &Application, service: &Install1) -> Rc<Install> {
        let frame = Frame::new(app, "Install skyarch");

        let welcome = page(
            "Welcome to skyarch",
            "A desktop you talk to, based on Arch Linux.",
        );
        if service.is_pretended() {
            welcome.append(&ui::notice(
                "This is a rehearsal: the disks are made up and nothing is installed.",
                Tone::Warning,
            ));
        }
        let absent = ui::notice(
            "Installing works only from skyarch's own USB stick or disc. Start the computer from \
             it and open this window there.",
            Tone::Plain,
        );
        absent.set_visible(false);
        welcome.append(&absent);
        welcome.append(&ui::muted(
            "Before anything on this computer is changed you see what will happen, and have to \
             agree to it. You can also try skyarch first: nothing is kept then.",
        ));
        frame.add(InstallPage::Welcome, &welcome);

        let (disclaimer, agreed) = notice::disclaimer(false);
        frame.add(InstallPage::Disclaimer, &disclaimer);

        let locale = page(
            "Language and keyboard",
            "How dates and numbers are written, and what your keys type.",
        );
        let language = Select::searchable("Language");
        let keyboard = Select::searchable("Keyboard");
        let keyboard_field = Field::new("Keyboard", keyboard.root());
        let form = ui::card();
        form.append(Field::new("Language", language.root()).root());
        form.append(keyboard_field.root());
        let attempt = ui::input("Type here");
        attempt.set_enable_undo(false);
        let trying = Field::new("Try the keyboard", &attempt)
            .with_help("Try the signs you're unsure about, not your whole password.");
        form.append(trying.root());
        locale.append(&form);
        frame.add(InstallPage::Locale, &locale);

        let networks = NetworkList::new(frame.toasts());
        let network = page(
            "Network",
            "skyarch is downloaded while it is installed, so it needs the internet.",
        );
        network.append(networks.root());
        frame.add(InstallPage::Network, &network);

        let disk = page(
            "Disk",
            "Where skyarch goes. Nothing is changed before the last page.",
        );
        let disks = gtk::Box::new(Orientation::Vertical, 8);
        disk.append(&disks);
        let again =
            ui::button_with_icon("lucide-refresh-cw-symbolic", "Look again", Variant::Ghost);
        again.set_halign(Align::Start);
        disk.append(&again);
        let places = gtk::Box::new(Orientation::Vertical, 8);
        disk.append(&places);
        let windows = ui::notice(WINDOWS, Tone::Warning);
        windows.set_visible(false);
        disk.append(&windows);
        let encrypt = ui::switch();
        encrypt.set_active(system::is_portable());
        let options = ui::list();
        options.append(
            Row::new(
                "Encrypt it",
                "Nobody can read it without your passphrase, not even with the disk in their \
                 hands. It is asked for at every start.",
            )
            .with_icon("lucide-lock-symbolic")
            .with(&encrypt)
            .root(),
        );
        disk.append(&options);
        frame.add(InstallPage::Disk, &disk);

        let you = page("You", "Your name and password, to log in to this computer.");
        let entry = |placeholder: &str| {
            let entry = ui::input(placeholder);
            entry.set_activates_default(true);
            entry
        };
        let name = entry("ada");
        let user = Field::new("User name", &name).with_help("Small letters, as in ada.");
        let computer = entry("");
        computer.set_text(&Answers::default().host);
        let host = Field::new("Computer's name", &computer)
            .with_help("What other devices on your network see.");
        let form = ui::card();
        form.append(user.root());
        let passwords = Passwords::new();
        let with_name = gtk::Box::new(Orientation::Vertical, 0);
        form.append(&with_name);
        form.append(host.root());
        you.append(&form);
        frame.add(InstallPage::User, &you);

        let timezone = page("Time zone", "Find it by its nearest large city.");
        let zone = Select::searchable("Time zone");
        let form = ui::card();
        let zone_field = Field::new("City", zone.root());
        form.append(zone_field.root());
        timezone.append(&form);
        frame.add(InstallPage::Timezone, &timezone);

        let review = page("Is this right?", "");
        let review_content = gtk::Box::new(Orientation::Vertical, 14);
        review.append(&review_content);
        frame.add(InstallPage::Review, &review);

        let progress = ui::column();
        let scene = gtk::Box::new(Orientation::Vertical, 14);
        progress.append(&scene);
        let (details, lines_label) = details();
        progress.append(&details);
        frame.add(InstallPage::Progress, &progress);

        let done = page(
            "skyarch is installed",
            "Restart the computer, and take the USB stick or disc out when the screen goes \
             dark. After you log in, a second window sets up your agents, a model and speech.",
        );
        let beside = ui::muted(BESIDE);
        done.append(&beside);
        let back_from_nvidia = ui::muted(way_back(true));
        done.append(&back_from_nvidia);
        frame.add(InstallPage::Done, &done);

        let card = skyarch_nvidia::has_card();
        let held = ui::muted("");
        held.set_xalign(0.5);
        held.set_justify(gtk::Justification::Center);
        let erase = ui::input("");
        erase.set_activates_default(true);
        let install = Rc::new(Install {
            frame,
            service: service.clone(),
            here: Cell::default(),
            way: RefCell::default(),
            drawn: Cell::default(),
            answers: RefCell::new(Answers {
                encrypt: encrypt.is_active(),
                ..Answers::default()
            }),
            lists: RefCell::default(),
            status: RefCell::default(),
            card: Cell::new(card),
            back_from_nvidia,
            absent,
            agreed,
            language,
            keyboard,
            keyboard_field,
            attempt,
            chose_keyboard: Cell::default(),
            chose_zone: Cell::default(),
            networks,
            online: Cell::default(),
            disks,
            look_again: again,
            all: RefCell::default(),
            places,
            windows,
            beside,
            awaits_disks: Cell::default(),
            encrypt,
            user: (name, user),
            host: (computer, host),
            passwords,
            with_name,
            zone,
            zone_field,
            review: review_content,
            erase,
            scene: RefCell::default(),
            progress: scene,
            now: RefCell::default(),
            ring: Ring::new("lucide-hard-drive-symbolic", Tone::Bad),
            held,
            details,
            lines: RefCell::default(),
            lines_label,
        });
        install.connect();
        install.show();
        install
    }

    fn connect(self: &Rc<Self>) {
        // Calls a method while the window is there.
        fn on<A: 'static>(
            install: &Rc<Install>,
            act: impl Fn(&Rc<Install>, A) + 'static,
        ) -> impl Fn(A) + 'static {
            let install = Rc::downgrade(install);
            move |heard| {
                if let Some(install) = install.upgrade() {
                    act(&install, heard);
                }
            }
        }
        let back = on(self, |this, ()| {
            this.way.borrow_mut().back();
            this.show();
        });
        self.frame.connect_back(move || back(()));
        // Closed, the window can't show what the keys would do: then they do nothing.
        let closed = on(self, |this, ()| {
            this.passwords.clear();
            if this.status.borrow().state == State::Confirm {
                let service = this.service.clone();
                later(
                    move || service.cancel(),
                    |cancelled| {
                        if let Err(e) = cancelled {
                            eprintln!("skyarch-shell: cancelling the install: {e}");
                        }
                    },
                );
            }
        });
        self.window().connect_close_request(move |_| {
            closed(());
            glib::Propagation::Proceed
        });
        let skip = on(self, |this, ()| this.window().close());
        self.frame.connect_skip(move || skip(()));
        let next = on(self, |this, ()| this.next());
        self.frame.connect_next(move || next(()));
        self.connect_cancel();

        let chosen = on(self, |this, id: String| this.choose_language(&id));
        self.language
            .connect_chosen(move |id| chosen(id.to_owned()));
        let chosen = on(self, |this, id: String| {
            this.chose_keyboard.set(true);
            this.choose_keyboard(&id, true);
        });
        self.keyboard
            .connect_chosen(move |id| chosen(id.to_owned()));
        let chosen = on(self, |this, id: String| {
            this.chose_zone.set(true);
            this.answers.borrow_mut().timezone = id;
            this.show();
        });
        self.zone.connect_chosen(move |id| chosen(id.to_owned()));
        let online = on(self, |this, online| {
            this.online.set(online);
            this.show();
        });
        self.networks.connect_changed(online);
        let look = on(self, |this, ()| {
            this.frame.fail(None);
            this.look_for_disks();
        });
        self.look_again.connect_clicked(move |_| look(()));
        let encrypt = on(self, |this, encrypts| {
            this.answers.borrow_mut().encrypt = encrypts;
            this.passwords.set_encrypts(encrypts);
        });
        self.passwords.set_encrypts(self.encrypt.is_active());
        self.encrypt
            .connect_active_notify(move |switch| encrypt(switch.is_active()));

        let named = on(self, |this, name: String| {
            let problem = user_problem(&name).filter(|_| !name.is_empty());
            this.user.1.set_error(problem.as_deref());
            this.answers.borrow_mut().user = name;
            this.show();
        });
        self.user
            .0
            .connect_changed(move |entry| named(entry.text().into()));
        let named = on(self, |this, name: String| {
            this.host.1.set_error(host_problem(&name).as_deref());
            this.answers.borrow_mut().host = name;
            this.show();
        });
        self.host
            .0
            .connect_changed(move |entry| named(entry.text().into()));
        let typed = on(self, |this, ()| this.show());
        self.passwords.connect_changed(move || typed(()));
        let ticked = on(self, |this, ()| this.show());
        self.agreed.connect_active_notify(move |_| ticked(()));
        let typed = on(self, |this, ()| this.show());
        self.erase.connect_changed(move |_| typed(()));
    }

    /// Asks the system for its lists and whether it can install.
    fn read(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        later(
            || Ok(Lists::read()),
            move |lists| {
                if let (Some(this), Ok(lists)) = (this.upgrade(), lists) {
                    this.show_lists(lists);
                }
            },
        );
        let service = self.service.clone();
        let this = Rc::downgrade(self);
        later(
            move || Ok(service.is_here()),
            move |here| {
                if let Some(this) = this.upgrade() {
                    this.show_here(here.unwrap_or(false));
                }
            },
        );
    }

    pub fn window(&self) -> &ApplicationWindow {
        self.frame.window()
    }

    pub fn present(&self) {
        self.frame.window().present();
    }

    fn show_here(self: &Rc<Self>, here: bool) {
        self.here.set(here);
        self.absent.set_visible(!here);
        self.show();
    }

    // Language, keyboard, time zone.

    fn show_lists(self: &Rc<Self>, lists: Lists) {
        let pairs: Vec<(&str, &str)> = lists
            .languages
            .iter()
            .map(|l| (l.id.as_str(), l.name.as_str()))
            .collect();
        self.language.set_choices(&pairs);
        let pairs: Vec<(String, &str)> = lists
            .keyboards
            .iter()
            .map(|k| (k.id(), k.name.as_str()))
            .collect();
        self.keyboard.set_choices(&pairs);
        let pairs: Vec<(&str, &str)> = lists
            .zones
            .iter()
            .map(|z| (z.id.as_str(), z.name.as_str()))
            .collect();
        self.zone.set_choices(&pairs);

        let known = |id: &str| lists.languages.iter().any(|l| l.id == id);
        let language = std::env::var("LANG").ok().filter(|id| known(id));
        let language = language.unwrap_or_else(|| "en_US.UTF-8".into());
        // The keys as they are now were chosen by somebody, or typed well enough to come here.
        let running = lists.running.as_ref().and_then(|(layout, variant)| {
            lists
                .keyboards
                .iter()
                .find(|k| k.layout == *layout && k.variant == *variant)
                .map(Keyboard::id)
        });
        *self.lists.borrow_mut() = lists;
        self.language.choose(Some(&language));
        self.answers.borrow_mut().locale = self.language.chosen().unwrap_or_default();
        // Otherwise the keys have to become what the page says they are.
        let set = running.is_none();
        self.suggest(running, set);
        self.show();
    }

    fn choose_language(self: &Rc<Self>, id: &str) {
        self.answers.borrow_mut().locale = id.to_owned();
        self.suggest(None, true);
        self.show();
    }

    /// Suggests the keyboard and time zone people with the language chosen have, where the person
    /// hasn't chosen their own; `keyboard` instead, if given. `set` it for this session too. A time
    /// zone the system has been set to comes before the language's.
    fn suggest(self: &Rc<Self>, keyboard: Option<String>, set: bool) {
        let locale = self.answers.borrow().locale.clone();
        let (keyboard, zone) = {
            let lists = self.lists.borrow();
            let theirs = regions::keyboard_for(&locale, &lists.keyboards).map(Keyboard::id);
            let theirs_too = regions::zone_for(&locale, &lists.zones).map(|zone| zone.id.clone());
            let zone = lists.zone.clone().or(theirs_too);
            (keyboard.or(theirs), zone)
        };
        if let Some(keyboard) = keyboard.filter(|_| !self.chose_keyboard.get()) {
            self.keyboard.choose(Some(&keyboard));
            self.choose_keyboard(&keyboard, set);
        }
        // The review has one already, and can't do with none.
        let needed = zone.is_none() && self.way.borrow().is_changing();
        if !self.chose_zone.get() && !needed {
            self.zone.choose(zone.as_deref());
            self.answers.borrow_mut().timezone = zone.unwrap_or_default();
        }
    }

    fn choose_keyboard(self: &Rc<Self>, id: &str, set: bool) {
        let xkb = {
            let lists = self.lists.borrow();
            let keyboard = lists.keyboards.iter().find(|k| k.id() == id);
            keyboard.map(Keyboard::xkb)
        };
        let Some(xkb) = xkb else { return };
        self.keyboard_field.set_help(if xkb.options.is_empty() {
            ""
        } else {
            "It comes with the US one, for names and commands: Alt + Shift switches between them."
        });
        let changed = self.answers.borrow().keyboard.as_ref() != Some(&xkb);
        self.answers.borrow_mut().keyboard = Some(xkb.clone());
        // A rehearsal changes nothing of this computer.
        if set && changed && !self.service.is_pretended() {
            let toasts = self.frame.toasts().clone();
            later(
                move || use_keyboard(&xkb),
                move |used| {
                    if let Err(e) = used {
                        toasts.show(&format!("The keyboard stays as it was: {e}"), Tone::Bad);
                    }
                },
            );
        }
        self.show();
    }

    // The disks.

    fn look_for_disks(self: &Rc<Self>) {
        if self.disks.first_child().is_none() {
            self.disks.append(&ui::skeleton(-1, 56));
            self.disks.append(&ui::skeleton(-1, 56));
        }
        let service = self.service.clone();
        let this = Rc::downgrade(self);
        later(
            move || service.disks(),
            move |disks| {
                let Some(this) = this.upgrade() else { return };
                match disks {
                    Ok(disks) => this.show_disks(&disks),
                    Err(e) => {
                        ui::clear(&this.disks);
                        this.set_disk(None);
                        if this.way.borrow().page() == InstallPage::Disk {
                            let again = Rc::downgrade(&this);
                            let again: Act = Rc::new(move || {
                                if let Some(this) = again.upgrade() {
                                    this.look_for_disks();
                                }
                            });
                            this.frame.fail(Some((&e, Some(again))));
                        }
                        this.show();
                    }
                }
            },
        );
    }

    fn show_disks(self: &Rc<Self>, disks: &[Disk]) {
        // The keyboard begins at the disks, which weren't there when the page was, and stays at them
        // when they are made anew; not when it has gone on to something else.
        let focus = GtkWindowExt::focus(self.window());
        let entered = self.awaits_disks.take();
        let at_disks = match &focus {
            Some(focus) => {
                focus.is_ancestor(&self.disks)
                    || entered && focus == self.look_again.upcast_ref::<gtk::Widget>()
            }
            None => entered,
        };
        ui::clear(&self.disks);
        if disks.is_empty() {
            self.disks.append(&ui::nothing(
                "lucide-hard-drive-symbolic",
                "No disk was found.",
            ));
        }
        // The one chosen, if it is still the same one.
        let chosen = self.answers.borrow().disk.clone();
        let chosen = disks
            .iter()
            .find(|disk| disk.usable && chosen.as_ref().is_some_and(|c| c.id == disk.id))
            .or_else(|| suggested(disks))
            .cloned();
        let cards = RadioCards::new("Disk", Orientation::Vertical);
        for disk in disks {
            cards
                .add(
                    &disk.id,
                    disk.title(),
                    &disk.detail(),
                    "lucide-hard-drive-symbolic",
                )
                .set_sensitive(disk.usable);
        }
        cards.choose(chosen.as_ref().map(|disk| disk.id.as_str()));
        *self.all.borrow_mut() = disks.to_vec();
        self.set_disk(chosen);
        let this = Rc::downgrade(self);
        let all = disks.to_vec();
        cards.connect_chosen(move |id| {
            if let Some(this) = this.upgrade() {
                this.set_disk(all.iter().find(|disk| disk.id == id).cloned());
                this.show();
            }
        });
        self.disks.append(cards.root());
        if at_disks && self.way.borrow().page() == InstallPage::Disk {
            cards.root().child_focus(gtk::DirectionType::TabForward);
        }
        self.show();
    }

    /// The review never shows another disk than the one that is erased: the list may come when the
    /// person is there already. What they typed was for the one before.
    fn set_disk(self: &Rc<Self>, disk: Option<Disk>) {
        let changed = self.answers.borrow().disk != disk;
        if changed {
            let place = disk.as_ref().and_then(Disk::first_place);
            let mut answers = self.answers.borrow_mut();
            answers.disk = disk;
            answers.place = place;
        }
        if changed || self.places.first_child().is_none() {
            self.draw_places();
        }
        if changed && self.drawn.get() == Some(InstallPage::Review) {
            self.draw_review();
        }
    }

    /// The choice of a place on the disk chosen: one card for each way, and the partitions for the one that
    /// takes one of them.
    fn draw_places(self: &Rc<Self>) {
        const FREE: &str = "free";
        const ONE: &str = "partition";
        const ALL: &str = "disk";
        ui::clear(&self.places);
        let (disk, place) = {
            let answers = self.answers.borrow();
            (answers.disk.clone(), answers.place.clone())
        };
        let Some(disk) = disk.filter(Disk::has_places) else {
            return;
        };
        self.places
            .append(&ui::muted(&format!("On it: {}.", disk.contents())));
        let ways = RadioCards::new("Where on the disk", Orientation::Vertical);
        let free = if disk.free.usable {
            let room = skyarch_setup::install::size(disk.free.size);
            format!("{room}. Everything that is on the disk stays.")
        } else {
            disk.free.why.clone()
        };
        ways.add(FREE, "Use the free space", &free, "lucide-plus-symbolic")
            .set_sensitive(disk.free.usable);
        let has_one = disk.partitions.iter().any(|part| part.room.usable);
        let one = if has_one {
            "Only that one is erased. Everything else on the disk stays."
        } else {
            "None of the partitions on this disk can be used for it."
        };
        ways.add(
            ONE,
            "Use one partition",
            one,
            "lucide-square-dashed-symbolic",
        )
        .set_sensitive(has_one);
        ways.add(
            ALL,
            "Erase the whole disk",
            "Everything on the disk is erased.",
            "lucide-hard-drive-symbolic",
        );
        let parts = RadioCards::new("Partition", Orientation::Vertical);
        for part in &disk.partitions {
            parts
                .add(&part.name, &part.title(), &part.detail(), "")
                .set_sensitive(part.room.usable);
        }
        parts.root().set_margin_start(28);
        ways.choose(place.as_ref().map(|place| match place {
            Place::Free => FREE,
            Place::Disk => ALL,
            Place::Partition(_) => ONE,
        }));
        if let Some(Place::Partition(name)) = &place {
            parts.choose(Some(name));
        }
        parts
            .root()
            .set_visible(matches!(place, Some(Place::Partition(_))));

        let this = Rc::downgrade(self);
        let list = parts.clone();
        ways.connect_chosen(move |way| {
            list.root().set_visible(way == ONE);
            let place = match way {
                FREE => Some(Place::Free),
                ALL => Some(Place::Disk),
                _ => list.chosen().map(Place::Partition),
            };
            if let Some(this) = this.upgrade() {
                this.answers.borrow_mut().place = place;
                this.show();
            }
        });
        let this = Rc::downgrade(self);
        parts.connect_chosen(move |name| {
            if let Some(this) = this.upgrade() {
                this.answers.borrow_mut().place = Some(Place::Partition(name.to_owned()));
                this.show();
            }
        });
        // The partitions belong to the way above them.
        let all = ways.root();
        all.insert_child_after(
            parts.root(),
            all.first_child().and_then(|c| c.next_sibling()).as_ref(),
        );
        self.places.append(all);
    }

    // The way through.

    fn next(self: &Rc<Self>) {
        let page = self.way.borrow().page();
        match page {
            InstallPage::Review => self.start(),
            InstallPage::Progress => {}
            InstallPage::Done => self.restart(),
            _ => {
                self.way.borrow_mut().next(self.online.get());
                self.show();
            }
        }
    }

    /// Whether the page is filled in.
    fn is_ready(&self, page: InstallPage) -> bool {
        let answers = self.answers.borrow();
        let filled = answers.problem(page).is_none();
        match page {
            InstallPage::Welcome => self.here.get(),
            InstallPage::Disclaimer => self.agreed.is_active(),
            InstallPage::Network => self.online.get(),
            InstallPage::User => filled && self.passwords.are_ready(),
            InstallPage::Review => {
                let typed = self.erase.text();
                let is_typed = answers.erases().is_none_or(|name| name == typed.trim());
                answers.unanswered().is_none() && self.passwords.are_ready() && is_typed
            }
            _ => filled,
        }
    }

    /// Shows where the person is, and what can be done there.
    fn show(self: &Rc<Self>) {
        let page = {
            let way = self.way.borrow();
            self.frame.show(way.flow(), |page| way.is_done(page));
            way.page()
        };
        let (changing, has_back) = {
            let way = self.way.borrow();
            (way.is_changing(), way.has_back())
        };
        let before = self.drawn.replace(Some(page));
        if before != Some(page) {
            if before == Some(InstallPage::Locale) {
                self.attempt.set_text("");
            }
            self.enter(page);
        }
        let (erases, keeps_windows, is_beside) = {
            let answers = self.answers.borrow();
            let is_beside = !matches!(answers.place, None | Some(Place::Disk));
            // Not before it is clear that it stays.
            let keeps = answers.place.is_some() && answers.keeps_windows(&self.all.borrow());
            (answers.erases().is_some(), keeps, is_beside)
        };
        self.windows.set_visible(keeps_windows);
        self.beside.set_visible(is_beside);
        self.frame
            .set_destructive(page == InstallPage::Review && erases);
        self.frame
            .set_skip((page == InstallPage::Welcome).then_some("Try it first"));
        let words = match page {
            InstallPage::Welcome => "Install",
            InstallPage::Review if erases => "Erase and install",
            InstallPage::Review => "Install",
            InstallPage::Done => "Restart",
            _ if changing => "Done",
            _ => "Next",
        };
        self.frame.set_next(words, self.is_ready(page));
        if !has_back {
            self.frame.hide_back();
        }
        self.back_from_nvidia
            .set_visible(self.answers.borrow().nvidia);
        if page == InstallPage::Timezone {
            let missing = self.answers.borrow().problem(page);
            self.zone_field.set_help(&missing.unwrap_or_default());
        }
        let cancels = self.cancels().filter(|_| page == InstallPage::Progress);
        self.frame.set_cancel(cancels);
        self.frame
            .show_foot(page != InstallPage::Progress || cancels.is_some());
    }

    /// Whether what the service does can still be stopped, and how *Cancel* looks: it comes first
    /// when another program asked.
    fn cancels(&self) -> Option<Variant> {
        let status = self.status.borrow();
        let anothers = status.state == State::Confirm && !self.is_ours(status.confirm.as_ref());
        status.can_cancel().then_some(if anothers {
            Variant::Solid
        } else {
            Variant::Outline
        })
    }

    /// Whether this window asked for what the keys are waited for; also while that isn't known yet.
    fn is_ours(&self, confirm: Option<&Confirm>) -> bool {
        confirm.is_none_or(|confirm| self.service.is_ours(confirm))
    }

    /// Makes a page that depends on what came before it.
    fn enter(self: &Rc<Self>, page: InstallPage) {
        match page {
            InstallPage::Disk => {
                self.awaits_disks.set(true);
                self.look_for_disks();
            }
            InstallPage::User => self.ask_passwords_in(&self.with_name),
            InstallPage::Review => self.draw_review(),
            InstallPage::Progress => self.draw_progress(),
            _ => {}
        }
    }

    fn ask_passwords_in(&self, place: &gtk::Box) {
        let root = self.passwords.root();
        if root.parent().as_ref() != Some(place.upcast_ref()) {
            take_out(root);
            place.append(root);
        }
    }

    // The review.

    fn draw_review(self: &Rc<Self>) {
        // The field is used again, and what is typed in it isn't: each time it is meant anew.
        take_out(&self.erase);
        self.erase.set_text("");
        ui::clear(&self.review);
        let answers = self.answers.borrow().clone();
        let list = ui::list();
        let encrypted = if answers.encrypt {
            "encrypted"
        } else {
            "not encrypted"
        };
        let part = (answers.disk.as_ref().zip(answers.place.as_ref()))
            .and_then(|(disk, place)| disk.partition(place));
        let on = match (&answers.place, part) {
            (Some(Place::Free), _) => ", the free space".into(),
            (_, Some(part)) => format!(", the partition {} ({})", part.title(), part.name),
            _ => String::new(),
        };
        for (name, value, icon, page) in [
            (
                "Disk",
                match &answers.disk {
                    Some(disk) => format!("{}{on}, {encrypted}", disk.title()),
                    None => answers.problem(InstallPage::Disk).unwrap_or_default(),
                },
                "lucide-hard-drive-symbolic",
                InstallPage::Disk,
            ),
            (
                "Language and keyboard",
                self.languages_words(),
                "lucide-languages-symbolic",
                InstallPage::Locale,
            ),
            (
                "You",
                format!("{} on {}", answers.user, answers.host),
                "lucide-user-symbolic",
                InstallPage::User,
            ),
            (
                "Time zone",
                self.zone_words(),
                "lucide-clock-symbolic",
                InstallPage::Timezone,
            ),
        ] {
            let this = Rc::downgrade(self);
            let row = Row::new(name, &value)
                .with_icon(icon)
                .into_button(move |_| {
                    if let Some(this) = this.upgrade() {
                        this.way.borrow_mut().go(page);
                        this.show();
                    }
                });
            row.set_tooltip_text(Some("Change it"));
            list.append(&row);
        }
        self.draw_nvidia(&list);
        self.review.append(&list);

        if !self.passwords.are_ready() {
            let card = ui::card();
            card.append(&ui::title("Your password"));
            card.append(&ui::muted("Something is still missing here."));
            let place = gtk::Box::new(Orientation::Vertical, 0);
            card.append(&place);
            self.ask_passwords_in(&place);
            self.review.append(&card);
        }

        let (Some(disk), Some(place)) = (&answers.disk, &answers.place) else {
            return;
        };
        let size = skyarch_setup::install::size;
        let whole = format!("{}, {} ({})", disk.title(), size(disk.size), disk.name);
        let rest = match disk.stays(place) {
            names if names.is_empty() => "Nothing else on the disk is changed.".into(),
            names => format!("Nothing else on the disk is changed: {names} stay as they are."),
        };
        const SAVED: &str = "The disk's list of partitions is saved first.";
        let (words, tone) = match (place, disk.partition(place)) {
            (Place::Free, _) => (
                format!(
                    "skyarch goes into the free space of {whole}: {}. {} {rest} {SAVED}",
                    size(disk.free.size),
                    made(disk.free.size, answers.encrypt)
                ),
                Tone::Plain,
            ),
            (_, Some(part)) => (
                format!(
                    "Everything on this partition will be erased: {}, {} ({}). {}",
                    part.title(),
                    size(part.size),
                    part.name,
                    part.holds()
                ),
                Tone::Bad,
            ),
            _ => (
                format!(
                    "Everything on this disk will be erased: {whole}. {}",
                    disk.holds()
                ),
                Tone::Bad,
            ),
        };
        self.review.append(&ui::notice(&words, tone));
        if let Some(part) = disk.partition(place) {
            let words = format!("{} {rest} {SAVED}", made(part.size, answers.encrypt));
            self.review.append(&ui::notice(&words, Tone::Plain));
        }
        if answers.keeps_windows(&self.all.borrow()) {
            self.review.append(&ui::notice(WINDOWS, Tone::Warning));
        }
        if let Some(name) = answers.erases() {
            let card = ui::card();
            let words = format!("Type {name} to erase it and install skyarch");
            card.append(Field::new(&words, &self.erase).root());
            self.review.append(&card);
        }
    }

    /// Its driver, where there is a card for it, and why there is none for an old one.
    fn draw_nvidia(self: &Rc<Self>, list: &gtk::Box) {
        let row = match self.card.get() {
            Card::None => return,
            Card::Old => Row::new(
                "NVIDIA card",
                "Arch Linux has no NVIDIA driver for a card of this age any more. It works with the free one.",
            ),
            Card::New => {
                let on = ui::switch();
                on.set_active(self.answers.borrow().nvidia);
                let this = Rc::downgrade(self);
                on.connect_active_notify(move |on| {
                    if let Some(this) = this.upgrade() {
                        this.answers.borrow_mut().nvidia = on.is_active();
                    }
                });
                Row::new(
                    "NVIDIA's driver",
                    "Makes your NVIDIA card fast. New in skyarch and little tested, so it is off here: the setup after the first start offers it again.",
                )
                .with(&on)
            }
        };
        list.append(row.with_icon("lucide-monitor-symbolic").root());
    }

    fn languages_words(&self) -> String {
        let (lists, answers) = (self.lists.borrow(), self.answers.borrow());
        let language = lists.languages.iter().find(|l| l.id == answers.locale);
        let keyboard = self.keyboard.chosen();
        let keyboard = lists.keyboards.iter().find(|k| Some(k.id()) == keyboard);
        [language.map(|l| &l.name), keyboard.map(|k| &k.name)]
            .into_iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
            .join(" · ")
    }

    fn zone_words(&self) -> String {
        let (lists, answers) = (self.lists.borrow(), self.answers.borrow());
        let zone = lists.zones.iter().find(|z| z.id == answers.timezone);
        zone.map_or_else(String::new, |zone| zone.name.clone())
    }

    /// Hands it over to the service, which asks for the keys.
    fn start(self: &Rc<Self>) {
        if !self.is_ready(InstallPage::Review) {
            return;
        }
        let Some(answers) = self.answers.borrow().json(self.erase.text().trim()) else {
            return;
        };
        // Whatever comes of it: the name is typed anew for each try, and the passwords stay for one
        // but aren't to be looked at any more.
        self.erase.set_text("");
        self.passwords.hide();
        let secrets = match self.passwords.secrets() {
            Ok(secrets) => secrets,
            Err(e) => {
                self.frame.fail(Some((
                    &format!("The passwords can't be handed over: {e}"),
                    None,
                )));
                return;
            }
        };
        self.frame.fail(None);
        self.frame.set_busy(true);
        let service = self.service.clone();
        let this = Rc::downgrade(self);
        later(
            move || Ok(service.start(&answers, secrets)),
            move |begun| {
                let Some(this) = this.upgrade() else { return };
                this.frame.set_busy(false);
                match begun {
                    Ok(Ok(())) => {}
                    Ok(Err(refused)) => {
                        if let Some(page) = refused.page {
                            this.way.borrow_mut().go(page);
                        }
                        this.show();
                        this.frame.fail(Some((&refused.words, None)));
                    }
                    Err(e) => this.frame.fail(Some((&e, None))),
                }
                this.show();
                // Lost while nothing on the page could be used.
                if this.way.borrow().page() == InstallPage::Review {
                    this.erase.grab_focus();
                }
            },
        );
    }

    // What the service does.

    pub fn told(self: &Rc<Self>, told: &Told) {
        match told {
            // Can't be asked just now: what was known stays.
            Told::Status(None) => {}
            Told::Status(Some(status)) => self.show_status(status),
            Told::Line(line) => {
                {
                    let mut lines = self.lines.borrow_mut();
                    if lines.len() == LINES {
                        lines.pop_front();
                    }
                    lines.push_back(line.clone());
                }
                if let Some(row) = self.now.borrow().as_ref()
                    && let Some(words) = said(line)
                {
                    row.set_detail(&short(&words));
                }
                self.draw_lines();
            }
        }
    }

    fn show_status(self: &Rc<Self>, status: &Status) {
        let before = self.status.replace(status.clone());
        if status.state == State::Confirm && before.state != State::Confirm {
            // The lines are those of the last try, and the disk's name is typed for each.
            self.erase.set_text("");
            self.lines.borrow_mut().clear();
            self.draw_lines();
        }
        if status.state == State::Done {
            self.passwords.clear();
        }
        let is_beside = !matches!(self.answers.borrow().place, None | Some(Place::Disk));
        let ended = status.ended(&before, is_beside);
        let answers = self.answers.borrow().clone();
        self.way.borrow_mut().told(status.state, &answers);
        self.show();
        let page = self.way.borrow().page();
        if page == InstallPage::Progress {
            self.draw_progress();
        } else if let Some(why) = ended {
            self.frame.fail(Some((&why, None)));
        } else if before.state == State::Confirm
            && status.state == State::Ready
            && !status.message.is_empty()
        {
            self.frame.fail(Some((&status.message, None)));
        }
        if status.state == State::Confirm && status.holding {
            if !before.holding {
                let hold = status.confirm.as_ref().map_or(2, |confirm| confirm.hold);
                self.ring.fill_in(Duration::from_secs(hold));
                self.held.set_text("Keep holding…");
            }
        } else {
            self.ring.empty();
            self.held.set_text(&waiting_words(status.confirm.as_ref()));
        }
    }

    fn draw_progress(self: &Rc<Self>) {
        let status = self.status.borrow().clone();
        let scene = match status.state {
            State::Confirm => Scene::Keys(status.confirm.clone().map(Box::new)),
            State::Failed => Scene::Failed(stage(&status.stage)),
            _ => Scene::Stage(stage(&status.stage)),
        };
        if self.scene.borrow().as_ref() != Some(&scene) {
            // These two are used again.
            take_out(self.ring.root());
            take_out(&self.held);
            ui::clear(&self.progress);
            self.now.take();
            self.details.set_visible(!matches!(scene, Scene::Keys(_)));
            match &scene {
                Scene::Keys(confirm) => self.draw_keys(confirm.as_deref()),
                Scene::Stage(at) => self.draw_stages(*at, false),
                Scene::Failed(at) => self.draw_stages(*at, true),
            }
            *self.scene.borrow_mut() = Some(scene);
        }
        if status.state == State::Failed {
            let this = Rc::downgrade(self);
            let retry: Act = Rc::new(move || {
                if let Some(this) = this.upgrade() {
                    let answers = this.answers.borrow().clone();
                    this.way.borrow_mut().retry(&answers);
                    this.show();
                }
            });
            self.frame.fail(Some((&status.message, Some(retry))));
        }
    }

    /// What the service waits for. Nothing here says yes for the person.
    fn draw_keys(self: &Rc<Self>, confirm: Option<&Confirm>) {
        let ours = self.is_ours(confirm);
        self.progress.append(&ui::page_title(match confirm {
            _ if !ours => "Another program wants to install",
            Some(confirm) if !confirm.erases() => "Hold the keys to install",
            Some(Confirm {
                place: Some(Place::Partition(_)),
                ..
            }) => "Hold the keys to erase the partition",
            _ => "Hold the keys to erase the disk",
        }));
        if !ours {
            self.progress.append(&ui::notice(
                "This window didn't ask for this: another program did, and it chose the password. \
                 Unless you know which and why, cancel, and don't hold the keys.",
                Tone::Bad,
            ));
        }
        let card = ui::card();
        card.add_css_class("asked");
        card.set_accessible_role(gtk::AccessibleRole::Alert);
        self.progress.append(&card);
        let Some(confirm) = confirm else {
            card.append(&ui::spinner());
            return;
        };
        let (target, outcome) = confirm.target();
        card.append(&ui::title(&target));
        card.append(&ui::muted(outcome));
        // The window may be small, and the ring has to be in view.
        let account = format!("For {} on {}", confirm.user, confirm.host);
        let encrypted = match (confirm.encrypted, &confirm.place) {
            (true, None | Some(Place::Disk)) => "The disk will be encrypted",
            (false, None | Some(Place::Disk)) => "The disk won't be encrypted",
            (true, _) => "skyarch's part will be encrypted",
            (false, _) => "skyarch's part won't be encrypted",
        };
        card.append(
            Row::new(&account, encrypted)
                .with_icon("lucide-user-symbolic")
                .root(),
        );
        if !confirm.warning.is_empty() {
            card.append(&ui::notice(&confirm.warning, Tone::Warning));
        }
        let names: Vec<&str> = confirm.keys.split('+').collect();
        let caps = keys(&names);
        caps.set_halign(Align::Center);
        card.append(self.ring.root());
        card.append(&caps);
        card.append(&self.held);
        self.held.set_text(&waiting_words(Some(confirm)));
        card.update_property(&[gtk::accessible::Property::Label(&format!(
            "Hold {}. {target}: {outcome} For {} on {}. {encrypted}.",
            confirm.keys, confirm.user, confirm.host,
        ))]);
    }

    fn draw_stages(self: &Rc<Self>, at: usize, failed: bool) {
        self.progress.append(&ui::page_title(if failed {
            "It didn't work"
        } else {
            "Installing skyarch"
        }));
        if !failed {
            self.progress.append(&ui::muted(
                "This takes a while and needs nothing from you. Leave the computer on.",
            ));
        }
        let list = ui::list();
        for (index, (_, name)) in STAGES.iter().enumerate() {
            let row = Row::new(name, "");
            let row = if index == at && !failed {
                row.with(&ui::spinner())
            } else {
                row
            };
            let row = row.with_icon(if index < at {
                "lucide-circle-check-symbolic"
            } else if index == at && failed {
                "lucide-circle-alert-symbolic"
            } else {
                "lucide-circle-small-symbolic"
            });
            row.set_sensitive(index <= at);
            list.append(row.root());
            if index == at && !failed {
                *self.now.borrow_mut() = Some(row);
            }
        }
        self.progress.append(&list);
    }

    fn connect_cancel(&self) {
        let service = self.service.clone();
        let toasts = self.frame.toasts().clone();
        self.frame.connect_cancel(move |cancel| {
            ui::set_busy(cancel, true);
            let (service, toasts, cancel) = (service.clone(), toasts.clone(), cancel.clone());
            later(
                move || service.cancel(),
                move |cancelled| {
                    ui::set_busy(&cancel, false);
                    if let Err(e) = cancelled {
                        toasts.show(&e, Tone::Bad);
                    }
                },
            );
        });
    }

    fn draw_lines(&self) {
        let lines = self.lines.borrow();
        let text: Vec<&str> = lines.iter().map(String::as_str).collect();
        self.lines_label.set_text(&text.join("\n"));
    }

    fn restart(self: &Rc<Self>) {
        if self.service.is_pretended() {
            self.frame
                .toasts()
                .show("A rehearsal: the computer stays on.", Tone::Plain);
            return;
        }
        self.frame.set_busy(true);
        let this = Rc::downgrade(self);
        later(system::restart, move |restarted| {
            let Some(this) = this.upgrade() else { return };
            this.frame.set_busy(false);
            this.show();
            if let Err(e) = restarted {
                let words = format!("Restarting didn't work: {e}");
                this.frame.fail(Some((&words, None)));
            }
        });
    }
}

#[cfg(test)]
impl Install {
    /// The window, filled in, on one of its pages or on what `status` says, for the gallery. It asks
    /// no service.
    pub fn pictured(
        app: &Application,
        page: InstallPage,
        status: &Status,
        disks: &[Disk],
        place: Option<&Place>,
        card: Card,
    ) -> Rc<Install> {
        let service = Install1::new();
        service.count_ours("the window");
        let install = Install::with(app, &service);
        install.card.set(card);
        install.answers.borrow_mut().nvidia = card == Card::New && status.state == State::Done;
        install.show_here(true);
        // What comes after the first frame may not be drawn.
        install.online.set(true);
        install.show_lists(Lists {
            running: Some(("us".into(), String::new())),
            ..Lists::read()
        });
        install.encrypt.set_active(true);
        if place.is_some() {
            let mut answers = install.answers.borrow_mut();
            answers.disk = disks.first().cloned();
            answers.place = place.cloned();
        }
        install.show_disks(disks);
        install.user.0.set_text("ada");
        if page != InstallPage::Review {
            install.passwords.fill("not a password");
        }
        // Of several the person chooses, on that page.
        if page != InstallPage::Disk {
            let mut answers = install.answers.borrow_mut();
            answers.disk = disks.first().cloned();
            answers.place = Some(place.cloned().unwrap_or(Place::Disk));
        }
        if install.answers.borrow().timezone.is_empty() {
            install.zone.choose(Some("Europe/London"));
            install.answers.borrow_mut().timezone = "Europe/London".into();
        }
        // Its disks are these, not the computer's.
        if page == InstallPage::Disk {
            install.drawn.set(Some(page));
        }
        install.way.borrow_mut().go(page);
        install.show();
        install.show_status(status);
        for line in [
            "Installing packages: ['skyarch-desktop', 'gnome-text-editor']",
            "downloading firefox...",
        ] {
            install.told(&Told::Line(line.into()));
        }
        install
    }
}

/// Takes a widget out of the box it is in, to be put into another.
fn take_out(widget: &impl IsA<gtk::Widget>) {
    if let Some(place) = widget.parent().and_downcast::<gtk::Box>() {
        place.remove(widget);
    }
}

/// What to do, while the keys aren't held.
fn waiting_words(confirm: Option<&Confirm>) -> String {
    confirm.map_or_else(String::new, |confirm| {
        format!(
            "Hold them for {} seconds. If the ring doesn't fill, let go and press them again. If you \
             don't within {} seconds, nothing happens.",
            confirm.hold, confirm.seconds
        )
    })
}

/// What a line of the installer means, as much of it as fits under a stage's name.
fn short(line: &str) -> String {
    const MOST: usize = 70;
    if line.chars().count() <= MOST {
        return line.to_owned();
    }
    let cut: String = line.chars().take(MOST).collect();
    format!("{}…", cut.trim_end())
}

/// Sets the keyboard of this session, so that the passwords are typed as they will be at the login.
/// The installed system gets it from the service.
fn use_keyboard(keyboard: &Xkb) -> Result<(), String> {
    let set = format!(
        "hl.config({{ input = {{ kb_layout = {}, kb_variant = {}, kb_options = {} }} }})",
        lua_string(&keyboard.layout),
        lua_string(&keyboard.variant),
        lua_string(keyboard.options)
    );
    Instance::find()
        .and_then(|hyprland| hyprland.eval(&set))
        .map_err(|e| e.to_string())
}

/// What the installer says, folded away: *Details*, and the label its lines go on.
fn details() -> (gtk::Box, Label) {
    let root = gtk::Box::new(Orientation::Vertical, 8);
    let button = Row::new("Details", "").into_button(|_| {});
    let lines = ui::code("");
    lines.set_valign(Align::Start);
    let scrolled = ui::scrolled(&lines);
    scrolled.set_min_content_height(180);
    scrolled.set_max_content_height(180);
    // The newest line stays in view.
    let end = scrolled.vadjustment();
    end.connect_upper_notify(|end| end.set_value(end.upper() - end.page_size()));
    let revealer = ui::opener(&button, &scrolled);
    root.append(&button);
    root.append(&revealer);
    (root, lines)
}
