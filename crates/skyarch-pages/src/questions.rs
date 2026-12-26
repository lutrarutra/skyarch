//! The questions that the installer and the first start both ask: language and keyboard, name and password, time zone. What the
//! answers have to be is `skyarch_setup::install`'s to say.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::Orientation;
use gtk::prelude::*;
use skyarch_hypr::{Instance, lua_string};
use skyarch_setup::install::{Answers, InstallPage, host_problem, user_problem};
use skyarch_system::regions::{self, Keyboard, Language, Xkb, Zone};
use skyarch_ui::{self as ui, Field, Select, Toasts, Tone};

use crate::frame::page;
use crate::later::later;
use crate::passwords::Passwords;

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
    pub fn read() -> Lists {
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

/// The pages, and what was answered on them.
pub struct Questions {
    /// Language and keyboard.
    pub locale: gtk::Box,
    pub you: gtk::Box,
    pub timezone: gtk::Box,
    pub passwords: Rc<Passwords>,
    pub answers: RefCell<Answers>,
    /// There has to be a time zone: none is taken away again when another language is chosen.
    pub needs_zone: Cell<bool>,
    /// It is only shown how it would be: nothing of this computer changes.
    rehearses: bool,
    toasts: Toasts,
    lists: RefCell<Lists>,
    language: Select,
    keyboard: Select,
    keyboard_field: Field,
    /// Where the person tries it. Emptied with the page: some of a password may be in it.
    attempt: gtk::Entry,
    /// The person chose a keyboard, or a time zone: a language chosen later doesn't change it.
    chose_keyboard: Cell<bool>,
    chose_zone: Cell<bool>,
    user: (gtk::Entry, Field),
    host: (gtk::Entry, Field),
    /// Where the passwords are asked for on the page with the name.
    with_name: gtk::Box,
    zone: Select,
    zone_field: Field,
    changed: RefCell<Option<Box<dyn Fn()>>>,
}

impl Questions {
    /// `toasts` of the window say what didn't work.
    pub fn new(toasts: &Toasts, rehearses: bool) -> Rc<Questions> {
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

        let timezone = page("Time zone", "Find it by its nearest large city.");
        let zone = Select::searchable("Time zone");
        let form = ui::card();
        let zone_field = Field::new("City", zone.root());
        form.append(zone_field.root());
        timezone.append(&form);

        let questions = Rc::new(Questions {
            locale,
            you,
            timezone,
            passwords,
            answers: RefCell::default(),
            needs_zone: Cell::default(),
            rehearses,
            toasts: toasts.clone(),
            lists: RefCell::default(),
            language,
            keyboard,
            keyboard_field,
            attempt,
            chose_keyboard: Cell::default(),
            chose_zone: Cell::default(),
            user: (name, user),
            host: (computer, host),
            with_name,
            zone,
            zone_field,
            changed: RefCell::default(),
        });
        questions.ask_passwords();
        questions.connect();
        questions
    }

    /// Calls `act` after each change.
    pub fn connect_changed(&self, act: impl Fn() + 'static) {
        *self.changed.borrow_mut() = Some(Box::new(act));
    }

    fn show(&self) {
        let missing = self.answers.borrow().problem(InstallPage::Timezone);
        self.zone_field.set_help(&missing.unwrap_or_default());
        if let Some(changed) = self.changed.borrow().as_ref() {
            changed();
        }
    }

    fn connect(self: &Rc<Self>) {
        // Calls a method while the window is there.
        fn on<A: 'static>(
            questions: &Rc<Questions>,
            act: impl Fn(&Rc<Questions>, A) + 'static,
        ) -> impl Fn(A) + 'static {
            let questions = Rc::downgrade(questions);
            move |heard| {
                if let Some(questions) = questions.upgrade() {
                    act(&questions, heard);
                }
            }
        }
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
    }

    /// Has them to choose from, and suggests what fits this computer.
    pub fn show_lists(self: &Rc<Self>, lists: Lists) {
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
        let needed = zone.is_none() && self.needs_zone.get();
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
        if set && changed && !self.rehearses {
            let toasts = self.toasts.clone();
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

    /// The page with the keyboard was left.
    pub fn left_locale(&self) {
        self.attempt.set_text("");
    }

    /// Has the passwords on the page with the name.
    pub fn ask_passwords(&self) {
        self.ask_passwords_in(&self.with_name);
    }

    pub fn ask_passwords_in(&self, place: &gtk::Box) {
        let root = self.passwords.root();
        if root.parent().as_ref() != Some(place.upcast_ref()) {
            if let Some(before) = root.parent().and_downcast::<gtk::Box>() {
                before.remove(root);
            }
            place.append(root);
        }
    }

    pub fn languages_words(&self) -> String {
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

    pub fn zone_words(&self) -> String {
        let (lists, answers) = (self.lists.borrow(), self.answers.borrow());
        let zone = lists.zones.iter().find(|z| z.id == answers.timezone);
        zone.map_or_else(String::new, |zone| zone.name.clone())
    }

    // For pictures.

    pub fn fill_name(&self, name: &str) {
        self.user.0.set_text(name);
    }

    pub fn fill_zone(&self, zone: &str) {
        self.zone.choose(Some(zone));
        self.answers.borrow_mut().timezone = zone.into();
        self.show();
    }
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
