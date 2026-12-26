//! Default apps: which app opens web pages, folders, pictures and the rest, and which one opens the
//! files of an ending. It is what every app goes by (freedesktop.org's `mimeapps.list`), read and
//! written with GIO; the terminal has a list of its own (`xdg-terminals.list`).

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Orientation, gio};
use skyarch_apps::kinds::{BROWSER, KINDS, Kind, PDF};
use skyarch_apps::types::{self, Types};
use skyarch_apps::{App, Apps, LINK_OPENER};
use skyarch_ui::{self as ui, Dialog, Field, Row, Select, Toasts, Tone, Variant};

use crate::pieces::{Following, Rows, away, keep, window_of};

/// An app to choose: its desktop file ID and its name.
type Choice = (String, String);

/// What a row does with the app that was chosen in it.
type Act = Box<dyn Fn(&Rc<DefaultsPage>, &str)>;

/// Files of some endings, and the app the person chose for them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    types: Vec<String>,
    endings: Vec<String>,
    app: String,
}

/// The page. Keep it for as long as its [`root`](Self::root) is shown.
#[derive(Debug)]
pub struct DefaultsPage {
    root: gtk::Box,
    toasts: Toasts,
    /// In the order of [`KINDS`].
    kinds: Vec<(Row, Select)>,
    terminal: (Row, Select),
    /// Says which kinds have no app.
    without: gtk::Label,
    entries: Rows<(Entry, Vec<Choice>)>,
    none: gtk::Box,
    types: RefCell<Rc<Types>>,
    monitor: gio::AppInfoMonitor,
    heard: RefCell<Option<gtk::glib::SignalHandlerId>>,
    reading: RefCell<Option<Following>>,
}

impl Drop for DefaultsPage {
    fn drop(&mut self) {
        if let Some(heard) = self.heard.take() {
            self.monitor.disconnect(heard);
        }
    }
}

impl DefaultsPage {
    pub fn new(toasts: &Toasts) -> Rc<DefaultsPage> {
        let this = Rc::new_cyclic(|this: &std::rc::Weak<DefaultsPage>| {
            let root = gtk::Box::new(Orientation::Vertical, 12);
            let list = ui::list();
            let row = |name: &str, about: &str, chosen: Act| {
                let select = Select::new(name);
                let page = this.clone();
                select.connect_chosen(move |id| {
                    if let Some(page) = page.upgrade() {
                        chosen(&page, id);
                    }
                });
                let row = Row::new(name, about).with(select.root());
                row.root().set_visible(false);
                list.append(row.root());
                (row, select)
            };
            let mut kinds = Vec::new();
            let mut terminal = None;
            for kind in KINDS {
                kinds.push(row(
                    kind.name,
                    kind.about,
                    Box::new(move |page, id| page.choose_kind(kind, id)),
                ));
                if kind.name == "File manager" {
                    terminal = Some(row(
                        "Terminal",
                        "Commands, and apps that run in one",
                        Box::new(|page, id| page.choose_terminal(id)),
                    ));
                }
            }
            root.append(&list);
            let without = ui::muted("");
            without.set_wrap(true);
            without.set_xalign(0.0);
            without.set_visible(false);
            root.append(&without);

            root.append(&ui::heading("By file type"));
            let entries = Rows::new();
            root.append(entries.list());
            let none = gtk::Box::new(Orientation::Vertical, 0);
            let words = ui::muted("Choose an app for the files of one ending, such as .py.");
            words.set_wrap(true);
            words.set_xalign(0.0);
            none.append(&words);
            root.append(&none);
            let add =
                ui::button_with_icon("lucide-plus-symbolic", "Add a file type", Variant::Outline);
            add.set_halign(gtk::Align::Start);
            let page = this.clone();
            add.connect_clicked(move |_| {
                if let Some(page) = page.upgrade() {
                    page.ask_for_type();
                }
            });
            root.append(&add);

            let monitor = gio::AppInfoMonitor::get();
            let page = this.clone();
            let heard = monitor.connect_changed(move |_| {
                if let Some(page) = page.upgrade() {
                    page.read();
                }
            });
            DefaultsPage {
                root,
                toasts: toasts.clone(),
                kinds,
                terminal: terminal.expect("a file manager is among the kinds"),
                without,
                entries,
                none,
                types: RefCell::default(),
                monitor,
                heard: RefCell::new(Some(heard)),
                reading: RefCell::default(),
            }
        });
        this.read();
        this
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Reads all of it again, and shows it.
    fn read(self: &Rc<Self>) {
        let page = Rc::downgrade(self);
        let reading = keep(async move {
            let read = away(|| (Types::load(), types::chosen(), Apps::load())).await;
            if let (Some(page), Some((types, chosen, apps))) = (page.upgrade(), read) {
                *page.types.borrow_mut() = Rc::new(types);
                page.show(&chosen, &apps);
            }
        });
        // One that was still under way read what isn't true any more.
        *self.reading.borrow_mut() = Some(reading);
    }

    fn show(self: &Rc<Self>, chosen: &[(String, String)], apps: &Apps) {
        let mut without = Vec::new();
        let mut current = Vec::new();
        for (kind, (row, select)) in KINDS.iter().zip(&self.kinds) {
            let now = now(kind, chosen);
            // Not GIO's own list for a type: it leaves out what a folder's cache doesn't know yet, and
            // has an editor of any text for a calendar file.
            let mut choices = choices(gio::AppInfo::all(), |app| {
                app.should_show() && opens(app, kind.types[0])
            });
            // One that was chosen though it doesn't say that it opens this.
            if let Some(app) = now.as_deref().and_then(by_id) {
                include(&mut choices, &app);
            }
            row.root().set_visible(!choices.is_empty());
            if choices.is_empty() {
                without.push(kind.name.to_lowercase());
            }
            select.set_choices(&choices);
            select.choose(now.as_deref());
            current.push(now);
        }
        let (row, select) = &self.terminal;
        let terminals: Vec<Choice> = sorted(
            apps.all()
                .iter()
                .filter(|app| is_terminal(app) && !app.no_display)
                .map(|app| (app.id.clone(), app.name.clone()))
                .collect(),
        );
        row.root().set_visible(!terminals.is_empty());
        select.set_choices(&terminals);
        select.choose(apps.terminal().map(|app| app.id.as_str()));

        self.without.set_visible(!without.is_empty());
        self.without.set_text(&format!(
            "No app is installed for: {}.",
            without.join(", ").replace("pdf", "PDF")
        ));

        let openers = openers();
        let entries: Vec<_> = entries(chosen, &self.types.borrow(), |mime| {
            let kind = KINDS.iter().position(|kind| kind.types.contains(&mime))?;
            current[kind].clone()
        })
        .into_iter()
        // An app that is gone opens nothing.
        .filter_map(|entry| {
            let app = by_id(&entry.app)?;
            let mut choices = openers.clone();
            include(&mut choices, &app);
            Some((entry, choices))
        })
        .collect();
        self.none.set_visible(entries.is_empty());
        self.entries.list().set_visible(!entries.is_empty());
        self.entries
            .show(entries, |(entry, choices)| self.entry_row(entry, choices));
    }

    fn entry_row(self: &Rc<Self>, entry: &Entry, choices: &[Choice]) -> gtk::Widget {
        let name = some_of(&entry.endings);
        let select = Select::searchable(&name);
        select.set_choices(choices);
        select.choose(Some(&entry.app));
        let (page, types) = (Rc::downgrade(self), entry.types.clone());
        select.connect_chosen(move |id| {
            if let Some(page) = page.upgrade() {
                page.set(&types, id);
            }
        });
        let remove = ui::icon_button("lucide-x-symbolic", &format!("Remove {name}"));
        let (page, types) = (Rc::downgrade(self), entry.types.clone());
        remove.connect_clicked(move |_| {
            if let Some(page) = page.upgrade() {
                page.remove(&types);
            }
        });
        Row::new(&name, &described(&entry.types))
            .with(select.root())
            .with(&remove)
            .root()
            .clone()
            .upcast()
    }

    fn choose_kind(self: &Rc<Self>, kind: &Kind, id: &str) {
        let Some(app) = by_id(id) else { return };
        let chosen = types::chosen();
        let before = now(kind, &chosen);
        let own: HashSet<String> = chosen.into_iter().map(|(mime, _)| mime).collect();
        let own = |mime: &str| own.iter().any(|one| same(one, mime));
        let mut types: Vec<String> = kind
            .types
            .iter()
            .enumerate()
            .filter(|(at, mime)| {
                // Nothing it can't open, and nothing that was given to another app by itself.
                let given = own(mime) && owner(mime) != before;
                (*at == 0 || opens(&app, mime)) && !given
            })
            .map(|(_, mime)| (*mime).to_owned())
            .collect();
        // PDF documents that open in the browser open in the new one.
        if kind.types[0] == BROWSER && owner(PDF) == before && opens(&app, PDF) {
            types.push(PDF.to_owned());
        }
        self.set(&types, id);
    }

    /// Makes an app the one for these types.
    fn set(self: &Rc<Self>, types: &[String], id: &str) {
        let types = &with_other_names(types, &types::chosen());
        let done = by_id(id).ok_or_else(|| "This app isn't installed any more.".to_owned());
        let done = done.and_then(|app| {
            for mime in types {
                app.set_as_default_for_type(mime)
                    .map_err(|e| e.message().to_owned())?;
            }
            // A list of this desktop's own comes before the one that is written here.
            match types.iter().find(|mime| owner(mime).as_deref() != Some(id)) {
                Some(mime) => Err(format!(
                    "Another list of default apps decides about {mime}: look for *-mimeapps.list in \
                     ~/.config."
                )),
                None => Ok(()),
            }
        });
        if let Err(why) = done {
            self.toasts.show(&why, Tone::Bad);
        }
        self.read();
    }

    /// Leaves these types to what the system says again.
    fn remove(self: &Rc<Self>, types: &[String]) {
        for mime in &with_other_names(types, &types::chosen()) {
            gio::AppInfo::reset_type_associations(mime);
        }
        let (page, types) = (self.clone(), types.to_vec());
        gtk::glib::spawn_future_local(async move {
            let done = away(move || types.iter().try_for_each(|mime| types::forget(mime))).await;
            if let Some(Err(error)) = done {
                page.toasts.show(&error.to_string(), Tone::Bad);
            }
            page.read();
        });
    }

    fn choose_terminal(self: &Rc<Self>, id: &str) {
        let (page, id) = (self.clone(), id.to_owned());
        gtk::glib::spawn_future_local(async move {
            if let Some(Err(error)) = away(move || types::choose_terminal(&id)).await {
                page.toasts.show(&error.to_string(), Tone::Bad);
            }
            page.read();
        });
    }

    fn ask_for_type(self: &Rc<Self>) {
        let Some(window) = window_of(&self.root) else {
            return;
        };
        let dialog = Dialog::new(&window, "Add a file type", "");
        let ending = ui::input(".py");
        ending.set_activates_default(true);
        let field = Rc::new(Field::new("Files that end in", &ending));
        dialog.body().append(field.root());
        let app = Select::searchable("Open with");
        app.set_choices(&openers());
        let with = Rc::new(Field::new("Open with", app.root()));
        dialog.body().append(with.root());
        dialog.add_cancel("Cancel");
        let add = dialog.add_action("Add", Variant::Solid);

        let (types, about) = (self.types.borrow().clone(), Rc::downgrade(&field));
        ending.connect_changed(move |entry| {
            if let Some(field) = about.upgrade() {
                field.set_error(None);
                let help = types::ending(&entry.text()).map(|ending| meaning(&types, &ending));
                field.set_help(&help.unwrap_or_default());
            }
        });
        let missing = Rc::downgrade(&with);
        app.connect_chosen(move |_| {
            if let Some(with) = missing.upgrade() {
                with.set_error(None);
            }
        });
        let (page, closed) = (Rc::downgrade(self), dialog.window().downgrade());
        add.connect_clicked(move |_| {
            let Some(page) = page.upgrade() else { return };
            let Some(typed) = types::ending(&ending.text()) else {
                field.set_error(Some("Type the end of a file's name, such as .py."));
                return;
            };
            let Some(id) = app.chosen() else {
                with.set_error(Some("Choose an app."));
                return;
            };
            page.add(typed, id);
            if let Some(window) = closed.upgrade() {
                window.close();
            }
        });
        dialog.present();
    }

    fn add(self: &Rc<Self>, ending: String, id: String) {
        let known: Vec<String> = self
            .types
            .borrow()
            .of(&ending)
            .into_iter()
            .map(str::to_owned)
            .collect();
        if !known.is_empty() {
            self.set(&known, &id);
            return;
        }
        let page = self.clone();
        gtk::glib::spawn_future_local(async move {
            match away(move || types::make(&ending)).await {
                Some(Ok(mime)) => page.set(&[mime], &id),
                Some(Err(error)) => page.toasts.show(&error.to_string(), Tone::Bad),
                None => {}
            }
        });
    }
}

fn is_terminal(app: &App) -> bool {
    app.categories.iter().any(|c| c == "TerminalEmulator")
}

/// What a file that ends so is, and what else a choice for it is about.
fn meaning(types: &Types, ending: &str) -> String {
    let known = types.of(ending);
    if known.is_empty() {
        return "A new file type".to_owned();
    }
    let owned: Vec<String> = known.iter().map(|&mime| mime.to_owned()).collect();
    let mut words = described(&owned);
    let kind = KINDS
        .iter()
        .find(|kind| kind.types.len() == 1 && known.contains(&kind.types[0]));
    if let Some(kind) = kind {
        words += &format!(". It is what \"{}\" opens, which changes too", kind.name);
        return words;
    }
    let mut others: Vec<String> = Vec::new();
    for other in known.iter().flat_map(|mime| types.endings(mime)) {
        if other != ending && !others.iter().any(|said| said == other) {
            others.push(other.to_owned());
        }
    }
    if !others.is_empty() {
        words += &format!(". Also for {}", some_of(&others));
    }
    words
}

/// The endings as a person reads them, a few of them.
fn some_of(endings: &[String]) -> String {
    const MOST: usize = 4;
    let mut words: Vec<String> = endings
        .iter()
        .take(MOST)
        .map(|ending| format!(".{ending}"))
        .collect();
    if endings.len() > MOST {
        words.push(format!("{} more", endings.len() - MOST));
    }
    words.join(", ")
}

/// What the types are called: "Python script".
fn described(types: &[String]) -> String {
    let mut names: Vec<String> = Vec::new();
    for mime in types {
        let name = gio::content_type_get_description(mime).to_string();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.join(" or ")
}

fn id_of(app: &gio::AppInfo) -> Option<String> {
    app.id().map(|id| id.to_string())
}

fn by_id(id: &str) -> Option<gio::AppInfo> {
    gio::AppInfo::all()
        .into_iter()
        .find(|app| app.id().as_deref() == Some(id))
}

/// The app that opens a type now: for links the browser that skyarch's opener hands them on to.
fn owner(mime: &str) -> Option<String> {
    let id = id_of(&gio::AppInfo::default_for_type(mime, false)?)?;
    if id == LINK_OPENER {
        return Apps::load().default_for(mime).map(|app| app.id.clone());
    }
    Some(id)
}

/// Whether an app says itself that it opens a type.
fn opens(app: &gio::AppInfo, mime: &str) -> bool {
    app.supported_types().iter().any(|said| same(said, mime))
}

/// Whether two names mean the same type: `video/x-matroska` is the old one of `video/matroska`.
fn same(one: &str, other: &str) -> bool {
    one == other || gio::content_type_equals(one, other)
}

/// `types`, and their other names that the person's list has. Of several names for a type the first in the
/// list decides for all, so one left behind would keep what it says.
fn with_other_names(types: &[String], chosen: &[(String, String)]) -> Vec<String> {
    let mut all = types.to_vec();
    for (mime, _) in chosen {
        if !all.contains(mime) && types.iter().any(|one| same(one, mime)) {
            all.push(mime.clone());
        }
    }
    all
}

/// The app that is this kind's now: one that says so, or that the person chose for it.
fn now(kind: &Kind, chosen: &[(String, String)]) -> Option<String> {
    let says = |id: &str, mime: &str| by_id(id).is_some_and(|app| opens(&app, mime));
    current(kind.types, owner, says).filter(|id| {
        says(id, kind.types[0])
            || chosen
                .iter()
                .any(|(mime, app)| mime == kind.types[0] && app == id)
    })
}

/// Which app `types` are left to: of those that can open the first type, the one that has the most of
/// what it can open. So one ending given to another app doesn't make that one the kind's.
fn current(
    types: &[&str],
    owner: impl Fn(&str) -> Option<String>,
    opens: impl Fn(&str, &str) -> bool,
) -> Option<String> {
    let owners: Vec<Option<String>> = types.iter().map(|mime| owner(mime)).collect();
    let mut best: Option<(usize, usize, &String)> = None;
    for id in owners.iter().flatten() {
        if !opens(id, types[0]) {
            continue;
        }
        let has = owners.iter().flatten().filter(|one| *one == id).count();
        let could = types
            .iter()
            .zip(&owners)
            .filter(|(mime, owner)| owner.as_ref() == Some(id) || opens(id, mime))
            .count();
        // The first of equals stays: it has the first type.
        if best.is_none_or(|(most, of, _)| has * of > most * could) {
            best = Some((has, could, id));
        }
    }
    best.map(|(_, _, id)| id.clone())
        .or_else(|| owners.first().cloned().flatten())
}

/// The types with endings that the person gave to another app than `usual` says; those of one app
/// that share an ending are one entry.
fn entries(
    chosen: &[(String, String)],
    types: &Types,
    usual: impl Fn(&str) -> Option<String>,
) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for (mime, app) in chosen {
        let endings: Vec<String> = types.endings(mime).into_iter().map(str::to_owned).collect();
        if endings.is_empty() || usual(mime).as_ref() == Some(app) {
            continue;
        }
        let same = entries.iter_mut().find(|entry| {
            entry.app == *app && entry.endings.iter().any(|ending| endings.contains(ending))
        });
        match same {
            Some(entry) => {
                entry.types.push(mime.clone());
                // What they share is what was asked for: it goes first.
                let (mut shared, rest): (Vec<String>, Vec<String>) =
                    std::mem::take(&mut entry.endings)
                        .into_iter()
                        .partition(|ending| endings.contains(ending));
                shared.extend(rest);
                for ending in endings {
                    if !shared.contains(&ending) {
                        shared.push(ending);
                    }
                }
                entry.endings = shared;
            }
            None => entries.push(Entry {
                types: vec![mime.clone()],
                endings,
                app: app.clone(),
            }),
        }
    }
    entries.sort_by(|a, b| a.endings.cmp(&b.endings));
    entries
}

/// The apps that can be handed a file.
fn openers() -> Vec<Choice> {
    choices(gio::AppInfo::all(), |app| {
        app.should_show() && (app.supports_files() || app.supports_uris())
    })
}

fn choices(apps: Vec<gio::AppInfo>, fits: impl Fn(&gio::AppInfo) -> bool) -> Vec<Choice> {
    let mut choices = Vec::new();
    for app in apps.iter().filter(|app| fits(app)) {
        include(&mut choices, app);
    }
    choices
}

/// Adds an app, unless it is there.
fn include(choices: &mut Vec<Choice>, app: &gio::AppInfo) {
    if let Some(id) = id_of(app)
        && !choices.iter().any(|(there, _)| *there == id)
    {
        choices.push((id, app.name().to_string()));
        *choices = sorted(std::mem::take(choices));
    }
}

fn sorted(mut choices: Vec<Choice>) -> Vec<Choice> {
    choices.sort_by_key(|(id, name)| (name.to_lowercase(), id.clone()));
    choices
}

#[cfg(test)]
mod tests {
    use super::*;

    const PICTURES: &[&str] = &["image/png", "image/jpeg", "image/svg+xml", "image/tiff"];

    /// Who opens what: loupe all, firefox the first three, gimp the first two, code nothing it says.
    fn opens(id: &str, mime: &str) -> bool {
        let at = PICTURES.iter().position(|one| *one == mime).unwrap();
        at < match id {
            "loupe" => 4,
            "firefox" => 3,
            "gimp" => 2,
            _ => 0,
        }
    }

    fn kind_is(owners: [&str; 4]) -> Option<String> {
        current(
            PICTURES,
            |mime| {
                let at = PICTURES.iter().position(|one| *one == mime).unwrap();
                Some(owners[at].to_owned()).filter(|id| !id.is_empty())
            },
            opens,
        )
    }

    #[test]
    fn a_kind_is_the_app_that_has_what_it_can_open() {
        let is = |owners| kind_is(owners).unwrap_or_default();
        assert_eq!(is(["loupe"; 4]), "loupe");
        // Chosen as the viewer: what it can't open stays with the one before.
        assert_eq!(is(["firefox", "firefox", "firefox", "loupe"]), "firefox");
        // One ending given away.
        assert_eq!(is(["gimp", "loupe", "loupe", "loupe"]), "loupe");
        assert_eq!(is(["loupe", "loupe", "code", "loupe"]), "loupe");
        // Nobody says that they open it, but one was chosen.
        assert_eq!(is(["code", "", "", ""]), "code");
        assert_eq!(kind_is([""; 4]), None);
    }

    /// What the package gives the video player, which plays songs too, and what choosing others takes over are the same.
    #[test]
    fn all_videos_and_songs_of_the_system_go_with_the_player() {
        let list = include_str!("../../../config/applications/hyprland-mimeapps.list");
        let mut listed: Vec<&str> = list
            .lines()
            .filter_map(|line| line.strip_suffix("=io.github.celluloid_player.Celluloid.desktop;"))
            .collect();
        let plays = ["Video player", "Music player"];
        let kinds = KINDS.iter().filter(|kind| plays.contains(&kind.name));
        let mut types: Vec<&str> = kinds.flat_map(|kind| kind.types).copied().collect();
        listed.sort_unstable();
        types.sort_unstable();
        assert_eq!(listed, types);
    }

    #[test]
    fn another_name_of_a_type_goes_with_it() {
        let chosen = [
            ("video/x-matroska".to_owned(), "a.desktop".to_owned()),
            ("video/webm".to_owned(), "a.desktop".to_owned()),
        ];
        let types = ["video/x-matroska".to_owned()];
        assert_eq!(with_other_names(&types, &chosen), types);
        let same_name = ["text/x-none".to_owned()];
        assert_eq!(with_other_names(&same_name, &chosen), same_name);
        assert!(!same("video/webm", "video/mp4"));
        // Only where the MIME database knows both.
        if same("video/matroska", "video/x-matroska") {
            let types = with_other_names(&["video/matroska".to_owned()], &chosen);
            assert_eq!(types, ["video/matroska", "video/x-matroska"]);
        }
    }

    #[test]
    fn endings_are_told_a_few_at_a_time() {
        let endings = |all: &str| all.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(some_of(&endings("py")), ".py");
        assert_eq!(some_of(&endings("a b c d e f")), ".a, .b, .c, .d, 2 more");
    }
}
