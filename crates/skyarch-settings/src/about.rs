//! What this computer is, and the software on it.

use std::process::{Command, Stdio};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use skyarch_own::{Build, Places, Runs};
use skyarch_system::computer;
use skyarch_ui::{self as ui, Row, Toasts, Tone, Variant};

use crate::pieces::{asks_shell, away};
use crate::window::Made;

pub(crate) fn page(toasts: &Toasts) -> Made {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let software = [
        ("System", computer::system()),
        ("skyarch", env!("CARGO_PKG_VERSION").to_owned()),
        ("Kernel", computer::kernel()),
        ("Desktop", desktop()),
    ];
    let hardware = [
        ("Name", computer::name()),
        ("Model", computer::model()),
        ("Processor", computer::processor()),
        ("Memory", computer::memory()),
        ("Disk", computer::disk()),
    ];
    for (title, facts) in [("Software", &software[..]), ("Computer", &hardware[..])] {
        page.append(&ui::heading(title));
        let list = ui::list();
        // What a computer doesn't say of itself is left out.
        for (name, fact) in facts.iter().filter(|(_, fact)| !fact.is_empty()) {
            let words = ui::muted(fact);
            words.set_selectable(true);
            words.set_xalign(1.0);
            list.append(Row::new(name, "").with(&words).root());
        }
        // The way back to its page, for who passed by it in the setup.
        if title == "Computer" && skyarch_nvidia::state() != skyarch_nvidia::State::Nothing {
            let open = ui::button("Open", ui::Variant::Outline);
            ui::speak(&open, "Open the page on NVIDIA's driver");
            let told = toasts.clone();
            open.connect_clicked(move |_| {
                asks_shell("show-setup", Some("graphics".to_owned()), &told)
            });
            let about = "Whether it is used, and what to do when the screen stays black.";
            list.append(Row::new("NVIDIA's driver", about).with(&open).root());
        }
        page.append(&list);
        if title == "Software" {
            page.append(&own_version(toasts));
        }
    }
    (page.upcast(), Rc::new(()))
}

fn desktop() -> String {
    let session = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let gtk = format!(
        "GTK {}.{}.{}",
        gtk::major_version(),
        gtk::minor_version(),
        gtk::micro_version()
    );
    match session.is_empty() {
        true => gtk,
        false => format!("{session}, {gtk}"),
    }
}

/// Which skyarch runs, where there is one of the person's own (docs/own-builds.md): empty where there is none.
fn own_version(toasts: &Toasts) -> gtk::Box {
    let part = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let toasts = toasts.clone();
    // Anew each time it is seen: it may have been switched elsewhere.
    part.connect_map(move |part| fill(part, &toasts));
    part
}

fn fill(part: &gtk::Box, toasts: &Toasts) {
    while let Some(old) = part.first_child() {
        part.remove(&old);
    }
    let Some(places) = Places::user() else {
        return;
    };
    // One for another version is of no use beside one that is made anew already.
    let runs = match (places.runs(), places.ready()) {
        (Runs::Outdated(_), Some(_)) => Runs::Official,
        (runs, _) => runs,
    };
    let went_back = places.went_back();
    let build = match runs.chosen() {
        Some(build) => Some(build.clone()),
        None => places
            .ready()
            .or_else(|| places.builds().into_iter().next()),
    };
    let Some(build) = build else {
        return;
    };
    let (name, detail) = said(&runs, &build, went_back.map(|went| went.why).as_deref());
    let row = Row::new(&name, &detail);
    // One for another version can't be used before it is made anew.
    let fits = places
        .official()
        .is_ok_and(|official| official.commit == build.base);
    let row = match &runs {
        Runs::Own(_) => row.with(&switch(part, toasts, "Use the official version", "off")),
        Runs::AfterLogin(_) => row.with(&switch(part, toasts, "Keep the official version", "off")),
        Runs::Official if fits => row.with(&switch(part, toasts, "Use mine", "on")),
        Runs::Official | Runs::Outdated(_) => row,
    };
    part.append(&ui::heading("Your own version"));
    let list = ui::list();
    list.append(row.root());
    for change in &build.changes {
        let guards = match change.guards.is_empty() {
            true => String::new(),
            false => format!("\nCareful: it changes {}.", change.guards.join(", ")),
        };
        list.append(Row::new(&change.name, &format!("{}{guards}", change.why)).root());
    }
    part.append(&list);
}

/// What runs, and more about it. `why` is why the own version was left, if it was.
fn said(runs: &Runs, build: &Build, why: Option<&str>) -> (String, String) {
    let count = build.count();
    let (name, detail) = match (runs, why) {
        (Runs::Own(_), _) => (
            "Your own version runs",
            format!("With {count}, made from {}.", build.version),
        ),
        (Runs::AfterLogin(_), _) => (
            "The official version runs",
            format!("Yours, with {count}, starts when you log in again."),
        ),
        (Runs::Outdated(_), _) => (
            "The official version runs",
            format!(
                "It was updated, and yours, with {count}, was made for {}. Have your developer agent put your changes on the new one.",
                build.version
            ),
        ),
        (Runs::Official, Some(why)) => (
            "The official version runs",
            format!("Yours didn't work: {why}. It has {count}."),
        ),
        (Runs::Official, None) => (
            "The official version runs",
            format!("Yours is there too, with {count}."),
        ),
    };
    (name.to_owned(), detail)
}

/// A button that has `skyarch own` do `what`: the official one, which asks for a yes before it switches to an own
/// version.
fn switch(part: &gtk::Box, toasts: &Toasts, text: &str, what: &'static str) -> gtk::Button {
    let button = ui::button(text, Variant::Outline);
    let (part, toasts) = (part.downgrade(), toasts.clone());
    button.connect_clicked(move |button| {
        ui::set_busy(button, true);
        let (part, toasts) = (part.clone(), toasts.clone());
        glib::spawn_future_local(async move {
            let done = away(move || {
                Command::new("/usr/bin/skyarch")
                    .args(["own", what])
                    .stdin(Stdio::null())
                    .output()
            })
            .await;
            let failed = match done {
                Some(Ok(out)) if out.status.success() => None,
                Some(Ok(out)) => Some(String::from_utf8_lossy(&out.stderr).trim().to_owned()),
                Some(Err(e)) => Some(e.to_string()),
                None => Some("it didn't work".into()),
            };
            if let Some(why) = failed {
                let why = why
                    .lines()
                    .last()
                    .unwrap_or_default()
                    .trim_start_matches("skyarch: ");
                toasts.show(why, Tone::Warning);
            }
            if let Some(part) = part.upgrade() {
                fill(&part, &toasts);
            }
        });
    });
    button
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_which_version_runs_and_why() {
        let build = Build {
            version: "1.0".into(),
            changes: vec![skyarch_own::Change::default()],
            ..Build::default()
        };
        let says = |runs: Runs, why| said(&runs, &build, why);
        assert_eq!(
            says(Runs::Own(build.clone()), None).0,
            "Your own version runs"
        );
        for runs in [
            Runs::Official,
            Runs::AfterLogin(build.clone()),
            Runs::Outdated(build.clone()),
        ] {
            assert_eq!(says(runs, None).0, "The official version runs");
        }
        let (_, why) = says(Runs::Official, Some("its bar and chat don't start"));
        assert_eq!(
            why,
            "Yours didn't work: its bar and chat don't start. It has 1 change of yours."
        );
    }
}
