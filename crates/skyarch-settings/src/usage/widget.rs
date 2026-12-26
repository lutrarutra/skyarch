//! Draws the agents' usage: a list of limits and amounts, as plain rows of a label, a figure and,
//! where there is a share to show, a bar. The words carry what a bar's colour says. Rows wrap, so
//! the list fits a narrow window.

use std::cell::RefCell;

use gtk::prelude::*;
use gtk::{Align, Label, Orientation, pango};

use super::{AccountView, Row, SpendView, State};

/// An agent's limits and what it spent, at its row.
pub struct UsageList {
    root: gtk::Box,
    /// What it shows, to draw it again only on a change.
    shown: RefCell<(Option<AccountView>, Option<SpendView>)>,
}

impl std::fmt::Debug for UsageList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UsageList").finish_non_exhaustive()
    }
}

impl Default for UsageList {
    fn default() -> UsageList {
        UsageList::new()
    }
}

impl UsageList {
    pub fn new() -> UsageList {
        let root = gtk::Box::new(Orientation::Vertical, 10);
        root.add_css_class("usage");
        root.set_visible(false);
        UsageList {
            root,
            shown: RefCell::default(),
        }
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Shows the limits and the spend there are; nothing at all without either.
    pub fn show(&self, account: Option<AccountView>, spend: Option<SpendView>) {
        let wanted = (account, spend);
        if *self.shown.borrow() == wanted {
            return;
        }
        while let Some(child) = self.root.first_child() {
            self.root.remove(&child);
        }
        if let Some(account) = &wanted.0 {
            self.add_account(account);
        }
        if let Some(spend) = &wanted.1 {
            self.add_spend(spend);
        }
        self.root.set_visible(self.root.first_child().is_some());
        *self.shown.borrow_mut() = wanted;
    }

    fn add_account(&self, account: &AccountView) {
        let top = gtk::Box::new(Orientation::Horizontal, 8);
        let title = heading("Limits");
        title.set_hexpand(true);
        top.append(&title);
        if account.reading {
            let spinner = gtk::Spinner::new();
            spinner.set_spinning(true);
            spinner.set_valign(Align::Center);
            top.append(&spinner);
        }
        let read = quiet(if account.reading {
            "Reading…"
        } else {
            &account.read
        });
        top.append(&read);
        self.root.append(&top);
        if let Some(note) = &account.note {
            self.root.append(&quiet(note));
        }
        for row in &account.plan {
            self.root.append(&usage_row(row, -1));
        }
        if !account.beyond.is_empty() {
            self.root.append(&heading("Beyond the plan"));
            self.root.append(&quiet(
                "Drawn on once the plan's own limits are used up. It may cost extra.",
            ));
            for row in &account.beyond {
                self.root.append(&usage_row(row, -1));
            }
        }
        if let Some(problem) = &account.problem {
            let problem = quiet(problem);
            problem.add_css_class("failed");
            self.root.append(&problem);
        }
    }

    fn add_spend(&self, spend: &SpendView) {
        self.root.append(&heading("Spent"));
        for row in &spend.totals {
            self.root.append(&usage_row(row, -1));
        }
        self.root.append(&heading(spend.models_of));
        for row in &spend.models {
            self.root.append(&usage_row(row, -1));
        }
        for note in &spend.notes {
            self.root.append(&quiet(note));
        }
    }
}

/// A limit or an amount: its label and figure, its bar, and what more there is to say. Each text
/// asks for at most `chars` characters' width, where the row's width is what it asks for (a
/// popover); -1 for no such bound.
pub fn usage_row(row: &Row, chars: i32) -> gtk::Box {
    let root = gtk::Box::new(Orientation::Vertical, 4);
    root.add_css_class("usage-row");
    match row.state {
        State::Near => root.add_css_class("near"),
        State::Reached => root.add_css_class("reached"),
        State::Ok | State::Unknown => {}
    }
    if row.old {
        root.add_css_class("old");
    }
    let top = gtk::Box::new(Orientation::Horizontal, 12);
    let label = wrapped(&row.label);
    label.add_css_class("usage-label");
    label.set_hexpand(true);
    label.set_max_width_chars(chars);
    top.append(&label);
    let value = wrapped(&row.value);
    value.add_css_class("usage-value");
    value.set_xalign(1.0);
    value.set_max_width_chars(chars);
    value.set_justify(gtk::Justification::Right);
    top.append(&value);
    root.append(&top);
    if let Some(share) = row.bar {
        let bar = skyarch_ui::progress(&format!("{}: {}", row.label, row.value));
        bar.set_fraction(share);
        root.append(&bar);
    }
    if !row.detail.is_empty() {
        let detail = quiet(&row.detail);
        detail.set_max_width_chars(chars);
        root.append(&detail);
    }
    root
}

fn heading(text: &str) -> Label {
    let heading = wrapped(text);
    heading.add_css_class("usage-heading");
    heading
}

fn quiet(text: &str) -> Label {
    let label = wrapped(text);
    label.add_css_class("usage-detail");
    label
}

/// A label that wraps rather than widening what holds it, within a long word too (a model's name).
fn wrapped(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(pango::WrapMode::WordChar);
    label.set_natural_wrap_mode(gtk::NaturalWrapMode::Word);
    label
}
