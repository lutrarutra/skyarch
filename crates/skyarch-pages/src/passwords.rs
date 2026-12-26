//! The password for the login and, for an encrypted disk, the passphrase that unlocks it. They are
//! in GTK's password fields and nowhere else, in memory that is never written to a disk: read when
//! they are sent, through a pipe (`skyarch_setup::install1::secrets`). They stay for another try
//! until skyarch is installed or the window closed, but can't be looked at any more once they are
//! sent: somebody else may be at the computer by then. Nothing that is said here holds them.

use std::cell::{Cell, RefCell};
use std::io;
use std::os::fd::OwnedFd;
use std::rc::Rc;

use gtk::Orientation;
use gtk::prelude::*;
use skyarch_setup::install::{passphrase_hint, password_problem};
use skyarch_setup::install1::secrets;
use skyarch_ui::{self as ui, Field};

/// A secret, typed twice.
struct Twice {
    root: gtk::Box,
    first: gtk::PasswordEntry,
    second: gtk::PasswordEntry,
    first_field: Field,
    second_field: Field,
}

impl Twice {
    fn new(name: &str, again: &str) -> Twice {
        let (first, second) = (ui::password(name), ui::password(again));
        for entry in [&first, &second] {
            entry.set_activates_default(true);
            // The entry's menu can show it too.
            if let Some(text) = text(entry) {
                let entry = entry.downgrade();
                text.connect_visibility_notify(move |text| {
                    let hidden = entry.upgrade().is_some_and(|e| !e.shows_peek_icon());
                    if hidden && gtk::Text::is_visible(text) {
                        text.set_visibility(false);
                    }
                });
            }
            // Emptied, it holds nothing of what was sent.
            entry.connect_changed(|entry| {
                if entry.text().is_empty() && !entry.shows_peek_icon() {
                    entry.set_show_peek_icon(true);
                }
            });
        }
        let first_field = Field::new(name, &first);
        let second_field = Field::new(again, &second);
        let root = gtk::Box::new(Orientation::Vertical, 12);
        root.append(first_field.root());
        root.append(second_field.root());
        Twice {
            root,
            first,
            second,
            first_field,
            second_field,
        }
    }

    fn problem(&self) -> Option<&'static str> {
        password_problem(&self.first.text(), &self.second.text())
    }

    /// Says what is wrong once there is something to say it of: not that a field is still empty.
    fn mark(&self) {
        let first = self.first.text();
        let alone = password_problem(&first, &first).filter(|_| !first.is_empty());
        self.first_field.set_error(alone);
        let differs = alone.is_none() && !self.second.text().is_empty();
        self.second_field
            .set_error(self.problem().filter(|_| differs));
    }

    fn hide(&self) {
        for entry in [&self.first, &self.second] {
            if let Some(text) = text(entry) {
                text.set_visibility(false);
            }
            entry.set_show_peek_icon(entry.text().is_empty());
        }
    }

    fn clear(&self) {
        self.first.set_text("");
        self.second.set_text("");
    }
}

/// The part of a password field that shows its text, or dots.
fn text(entry: &gtk::PasswordEntry) -> Option<gtk::Text> {
    entry.delegate().and_downcast()
}

pub struct Passwords {
    root: gtk::Box,
    login: Twice,
    /// The login's password unlocks the disk too.
    same: gtk::CheckButton,
    disk: Twice,
    encrypts: Cell<bool>,
    changed: RefCell<Option<Box<dyn Fn()>>>,
}

impl Passwords {
    pub fn new() -> Rc<Passwords> {
        let login = Twice::new("Password", "The password again");
        let same = ui::checkbox("Unlock the disk with it too");
        same.set_active(true);
        let disk = Twice::new("Passphrase for the disk", "The passphrase again");
        let root = gtk::Box::new(Orientation::Vertical, 12);
        root.append(&login.root);
        root.append(&same);
        root.append(&disk.root);
        let passwords = Rc::new(Passwords {
            root,
            login,
            same,
            disk,
            encrypts: Cell::default(),
            changed: RefCell::default(),
        });
        for entry in [
            &passwords.login.first,
            &passwords.login.second,
            &passwords.disk.first,
            &passwords.disk.second,
        ] {
            let this = Rc::downgrade(&passwords);
            entry.connect_changed(move |_| {
                if let Some(this) = this.upgrade() {
                    this.update();
                }
            });
        }
        let this = Rc::downgrade(&passwords);
        passwords.same.connect_toggled(move |_| {
            if let Some(this) = this.upgrade() {
                this.update();
            }
        });
        passwords.update();
        passwords
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Whether the disk is encrypted, so that something has to unlock it.
    pub fn set_encrypts(&self, encrypts: bool) {
        if self.encrypts.replace(encrypts) != encrypts {
            self.update();
        }
    }

    /// Calls `act` after each change.
    pub fn connect_changed(&self, act: impl Fn() + 'static) {
        *self.changed.borrow_mut() = Some(Box::new(act));
    }

    /// Whether they can be sent.
    pub fn are_ready(&self) -> bool {
        self.login.problem().is_none() && (!self.is_apart() || self.disk.problem().is_none())
    }

    /// The field with the password for the login, for whoever sends it otherwise than through a pipe.
    pub fn login(&self) -> &gtk::PasswordEntry {
        &self.login.first
    }

    /// The pipe for the service, with them in it.
    pub fn secrets(&self) -> io::Result<OwnedFd> {
        let password = self.login.first.text();
        if !self.encrypts.get() {
            secrets(&password, None)
        } else if self.is_apart() {
            secrets(&password, Some(&self.disk.first.text()))
        } else {
            secrets(&password, Some(&password))
        }
    }

    /// Keeps them from being shown, until they are typed anew: they are being sent.
    pub fn hide(&self) {
        self.login.hide();
        self.disk.hide();
    }

    /// Empties the fields.
    pub fn clear(&self) {
        self.login.clear();
        self.disk.clear();
    }

    /// For pictures.
    pub fn fill(&self, words: &str) {
        self.login.first.set_text(words);
        self.login.second.set_text(words);
    }

    /// The disk has a passphrase of its own.
    fn is_apart(&self) -> bool {
        self.encrypts.get() && !self.same.is_active()
    }

    fn update(&self) {
        self.same.set_visible(self.encrypts.get());
        let apart = self.is_apart();
        self.disk.root.set_visible(apart);
        self.login.mark();
        self.disk.mark();
        let hint = |entry: &gtk::PasswordEntry| passphrase_hint(&entry.text()).unwrap_or_default();
        // Said of what unlocks the disk only: the login has the whole keyboard.
        let shared = self.encrypts.get() && !apart;
        self.login
            .first_field
            .set_help(if shared { hint(&self.login.first) } else { "" });
        self.disk.first_field.set_help(hint(&self.disk.first));
        if let Some(changed) = self.changed.borrow().as_ref() {
            changed();
        }
    }
}
