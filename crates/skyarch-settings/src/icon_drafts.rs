//! Icons that a developer agent drew and the person hasn't taken yet: the drafts of `skyarch-draw`, on the page of the icons.
//!
//! The button here is the only way from a draft into a set: the agent has no tool for it, and gets neither this page nor
//! its picture (skyarchd's `own::is_shells` goes by the title). What is taken is the draft as it was shown, also if the
//! agent goes on with it meanwhile.
//!
//! What starts the drawing only fills the field where the person starts their developer agent: they add their wish and send it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Align, Orientation, gio, glib};
use skyarch_draw::{Draft, Drafts, Themes};
use skyarch_icons::{Key, Named, Set, Sets};
use skyarch_ui::{self as ui, Row, Toasts, Tone, Variant};

use crate::icons::{from_file, original, quiet};
use crate::pieces::{Rows, asks_shell, away, persons, window_of};

/// The shell's action that has the person start their developer agent for icons.
const DRAW: &str = "draw-icons";
/// Several files change at once.
const SETTLE: Duration = Duration::from_millis(150);
const LARGE: i32 = 48;
const SMALL: i32 = 24;
const SAMPLES: usize = 6;

type Taken = Box<dyn Fn(&Set, bool, Themes)>;

/// What the rest of the page does for a draft.
pub struct Does {
    /// Shows this part's own page, or the page of the sets again.
    pub front: Box<dyn Fn(bool)>,
    /// A draft was taken: the set it is in now, and whether that is a new one.
    pub taken: Taken,
}

pub struct DraftsPart {
    toasts: Toasts,
    sets: Sets,
    drafts: Option<Drafts>,
    does: Does,
    /// Among the sets: that there are any, and each.
    section: gtk::Box,
    list: Rows<Listed>,
    /// An open one.
    page: gtk::Box,
    title: gtk::Label,
    about: gtk::Label,
    actions: gtk::Box,
    icons: Rows<Line>,
    opened: RefCell<Option<String>>,
    apps: RefCell<Vec<Named>>,
    originals: RefCell<gtk::IconTheme>,
    watched: RefCell<Vec<gio::FileMonitor>>,
    soon: Cell<bool>,
}

impl std::fmt::Debug for DraftsPart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DraftsPart").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Listed {
    id: String,
    name: String,
    about: String,
    samples: Vec<Shot>,
}

/// A picture's file, and what is in it: GTK is asked anew when that changed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shot {
    path: PathBuf,
    text: String,
    dark: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    draft: String,
    key: String,
    name: String,
    app: Option<Named>,
    shots: Vec<Shot>,
}

/// Has the person start their developer agent for icons: `words` stand in the field already.
pub fn ask(words: &str, toasts: &Toasts) {
    asks_shell(DRAW, Some(words.to_owned()), toasts);
}

/// The wish for one icon anew, to which the person adds how. The key is the icon's own name, as apps may share one.
pub fn anew(app: &str, key: &str, place: &str) -> String {
    format!("draw the icon of {app} ({key}) in the {place} anew: ")
}

impl DraftsPart {
    pub fn new(toasts: &Toasts, sets: Sets, does: Does) -> Rc<DraftsPart> {
        let section = gtk::Box::new(Orientation::Vertical, 12);
        section.append(&ui::heading("Drawn, not in use yet"));
        let list = Rows::new();
        section.append(list.list());
        section.set_visible(false);

        let page = gtk::Box::new(Orientation::Vertical, 12);
        let back = ui::button_with_icon("lucide-arrow-left-symbolic", "All sets", Variant::Ghost);
        back.set_halign(Align::Start);
        page.append(&back);
        let title = ui::title("");
        title.set_hexpand(true);
        let actions = gtk::Box::new(Orientation::Horizontal, 8);
        page.append(&ui::fold(&title, &actions));
        let about = ui::muted("");
        page.append(&about);
        let icons = Rows::new();
        page.append(icons.list());
        let this = Rc::new(DraftsPart {
            toasts: toasts.clone(),
            sets,
            drafts: Drafts::here(),
            does,
            section,
            list,
            page,
            title,
            about,
            actions,
            icons,
            opened: RefCell::default(),
            apps: RefCell::default(),
            originals: RefCell::new(gtk::IconTheme::new()),
            watched: RefCell::default(),
            soon: Cell::new(false),
        });
        this.on(&back, |this| this.close());
        this
    }

    /// The drafts, for the page of the sets: nothing without any.
    pub fn section(&self) -> &gtk::Box {
        &self.section
    }

    /// An open one.
    pub fn page(&self) -> &gtk::Box {
        &self.page
    }

    pub fn is_open(&self) -> bool {
        self.opened.borrow().is_some()
    }

    fn on(self: &Rc<Self>, button: &gtk::Button, act: impl Fn(&Rc<DraftsPart>) + 'static) {
        let this = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                act(&this);
            }
        });
    }

    /// Shows what there is, for these apps, whose own icons are in `originals`.
    pub fn show(self: &Rc<Self>, apps: &[Named], originals: gtk::IconTheme) {
        self.apps.replace(apps.to_vec());
        self.originals.replace(originals);
        self.read();
    }

    pub fn open(self: &Rc<Self>, id: &str) {
        self.opened.replace(Some(id.to_owned()));
        self.read();
    }

    fn close(&self) {
        if self.opened.take().is_some() {
            (self.does.front)(false);
        }
    }

    fn read(self: &Rc<Self>) {
        let Some(drafts) = self.drafts.clone() else {
            return;
        };
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let of = drafts.clone();
            let all = away(move || {
                let all = of.all();
                for draft in &all {
                    if let Err(e) = of.draw(draft) {
                        eprintln!("skyarch-settings: the pictures of {}: {e}", draft.id);
                    }
                }
                all
            })
            .await;
            if let (Some(this), Some(all)) = (this.upgrade(), all) {
                this.watch(&drafts, &all);
                this.show_all(&drafts, all);
            }
        });
    }

    fn watch(self: &Rc<Self>, drafts: &Drafts, all: &[Draft]) {
        // Without it nothing tells of the first draft.
        let _ = std::fs::create_dir_all(drafts.folder());
        let folders = all.iter().map(|draft| drafts.folder().join(&draft.id));
        let folders = [drafts.folder().to_owned()].into_iter().chain(folders);
        let watched = folders.filter_map(|folder| {
            let monitor = gio::File::for_path(folder)
                .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
                .ok()?;
            let this = Rc::downgrade(self);
            monitor.connect_changed(move |_, _, _, _| {
                if let Some(this) = this.upgrade() {
                    this.read_soon();
                }
            });
            Some(monitor)
        });
        for old in self.watched.replace(watched.collect()) {
            old.cancel();
        }
    }

    fn read_soon(self: &Rc<Self>) {
        if self.soon.replace(true) {
            return;
        }
        let this = Rc::downgrade(self);
        glib::timeout_add_local_once(SETTLE, move || {
            if let Some(this) = this.upgrade() {
                this.soon.set(false);
                this.read();
            }
        });
    }

    fn show_all(self: &Rc<Self>, drafts: &Drafts, all: Vec<Draft>) {
        // One that was begun and has nothing yet is the agent's business.
        let all: Vec<Draft> = all
            .into_iter()
            .filter(|draft| !draft.icons.is_empty())
            .collect();
        self.section.set_visible(!all.is_empty());
        let rows = all.iter().map(|draft| Listed {
            id: draft.id.clone(),
            name: draft.name.clone(),
            about: self.about(draft),
            samples: draft
                .icons
                .keys()
                .take(SAMPLES)
                .flat_map(|key| shots(drafts, draft, key).pop())
                .collect(),
        });
        self.list
            .show(rows.collect(), |draft| self.listed(draft).upcast());
        let opened = self.opened.borrow().clone();
        match opened.and_then(|id| all.into_iter().find(|draft| draft.id == id)) {
            Some(draft) => {
                self.show_one(drafts, draft);
                (self.does.front)(true);
            }
            None => self.close(),
        }
    }

    /// How much is in it and what for.
    fn about(&self, draft: &Draft) -> String {
        let set = draft.set.as_deref().and_then(|id| self.sets.find(id));
        about(draft, set.as_ref().map(|set| set.name.as_str()))
    }

    fn listed(self: &Rc<Self>, draft: &Listed) -> gtk::Button {
        let samples = gtk::Box::new(Orientation::Horizontal, 6);
        for shot in &draft.samples {
            samples.append(&seen(shot, SMALL));
        }
        let (this, id) = (Rc::downgrade(self), draft.id.clone());
        Row::new(&draft.name, &draft.about)
            .with(&samples)
            .into_button(move |_| {
                if let Some(this) = this.upgrade() {
                    this.open(&id);
                }
            })
    }

    fn show_one(self: &Rc<Self>, drafts: &Drafts, draft: Draft) {
        self.title.set_text(&draft.name);
        self.about.set_text(&self.about(&draft));
        let apps = self.apps.borrow();
        let lines = draft.icons.iter().map(|(key, drawn)| Line {
            draft: draft.id.clone(),
            key: key.clone(),
            name: drawn.name.clone(),
            app: apps.iter().find(|app| app.key.as_str() == key).cloned(),
            shots: shots(drafts, &draft, key),
        });
        self.icons
            .show(lines.collect(), |line| self.line(line).upcast());
        ui::clear(&self.actions);
        let set = draft.set.as_deref().and_then(|id| self.sets.find(id));
        let take = match &set {
            Some(set) => ui::button(&format!("Add to {}", set.name), Variant::Solid),
            None => ui::button("Use", Variant::Solid),
        };
        let more = ui::button("Change…", Variant::Outline);
        ui::speak(&more, &format!("Have {} changed", draft.name));
        let gone = ui::icon_button("lucide-trash-2-symbolic", "Throw this draft away");
        for button in [&take, &more, &gone] {
            self.actions.append(button);
        }
        let id = draft.id.clone();
        self.on(&more, move |this| {
            ask(&format!("change the draft {id}: "), &this.toasts)
        });
        let id = draft.id.clone();
        let name = draft.name.clone();
        self.on(&gone, move |this| this.ask_gone(&id, &name));
        self.on(&take, move |this| this.take(&draft));
    }

    fn line(self: &Rc<Self>, line: &Line) -> gtk::Box {
        let before = gtk::Box::new(Orientation::Horizontal, 8);
        if let Some(app) = &line.app {
            before.append(&original(
                app,
                &self.originals.borrow(),
                self.page.scale_factor(),
            ));
            let arrow = ui::icon("lucide-chevron-right-symbolic");
            arrow.set_pixel_size(14);
            arrow.add_css_class("ui-muted");
            before.append(&arrow);
        }
        for shot in &line.shots {
            before.append(&seen(shot, LARGE));
        }
        let redo = ui::button("Redo…", Variant::Outline);
        ui::speak(&redo, &format!("Have the icon of {} drawn anew", line.name));
        let words = anew(&line.name, &line.key, &format!("draft {}", line.draft));
        self.on(&redo, move |this| ask(&words, &this.toasts));
        Row::new(&line.name, "")
            .with_before(&before)
            .with(&redo)
            .root()
            .clone()
    }

    /// Makes a set of `draft`, as it was shown, or adds it to the one it is for: the person's click.
    fn take(self: &Rc<Self>, draft: &Draft) {
        let Some(drafts) = self.drafts.clone() else {
            return;
        };
        let (this, sets, draft) = (Rc::downgrade(self), self.sets.clone(), draft.clone());
        glib::spawn_future_local(async move {
            let themes = draft.themes;
            let made = away(move || {
                let new = draft.set.as_deref().and_then(|id| sets.find(id)).is_none();
                let set = draft.take(&sets)?;
                // What the agent drew since then waits still.
                if drafts.find(&draft.id).as_ref() == Some(&draft) {
                    drafts.remove(&draft.id)?;
                }
                Ok::<_, std::io::Error>((set, new))
            });
            let (made, Some(this)) = (made.await, this.upgrade()) else {
                return;
            };
            match made {
                Some(Ok((set, new))) => {
                    this.opened.take();
                    (this.does.front)(false);
                    (this.does.taken)(&set, new, themes);
                }
                Some(Err(why)) => this
                    .toasts
                    .show(&format!("That didn't work: {why}."), Tone::Bad),
                None => {}
            }
            this.read();
        });
    }

    fn ask_gone(self: &Rc<Self>, id: &str, name: &str) {
        let (Some(parent), Some(drafts)) = (window_of(&self.page), self.drafts.clone()) else {
            return;
        };
        let (this, id) = (Rc::downgrade(self), id.to_owned());
        let question = format!("Throw {name} away?");
        let words = "The icons in it are gone then. Your apps keep the icons they have.";
        persons(ui::confirm(
            &parent,
            &question,
            words,
            "Throw away",
            move || {
                let Some(this) = this.upgrade() else { return };
                if let Err(why) = drafts.remove(&id) {
                    this.toasts
                        .show(&format!("That didn't work: {why}."), Tone::Bad);
                }
                this.read();
            },
        ));
    }
}

/// The pictures of an icon in the themes that it is drawn for.
fn shots(drafts: &Drafts, draft: &Draft, key: &str) -> Vec<Shot> {
    // It names a file.
    let Some(key) = Key::new(key) else {
        return Vec::new();
    };
    let shot = |dark: &bool| {
        let text = draft.picture(key.as_str(), *dark)?;
        let path = drafts.file(draft, key.as_str(), *dark);
        Some(Shot {
            path,
            text,
            dark: *dark,
        })
    };
    draft.themes.each().iter().filter_map(shot).collect()
}

/// A picture on the ground that it is for, whatever theme is in use.
fn seen(shot: &Shot, size: i32) -> gtk::Image {
    let image = quiet(size);
    image.set_paintable(Some(&from_file(&shot.path, 2)));
    if size == LARGE {
        image.add_css_class(if shot.dark {
            "icon-on-dark"
        } else {
            "icon-on-light"
        });
    }
    image
}

fn about(draft: &Draft, set: Option<&str>) -> String {
    let count = match draft.icons.len() {
        1 => "1 icon".to_owned(),
        n => format!("{n} icons"),
    };
    let themes = match draft.themes {
        Themes::Both => "for light and dark",
        Themes::Light => "for the light theme",
        Themes::Dark => "for the dark theme",
    };
    match set {
        Some(set) => format!("{count} {themes} · to add to {set}"),
        None => format!("{count} {themes} · a new set"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyarch_draw::{Drawing, Style};

    #[test]
    fn a_draft_says_what_is_in_it_and_what_for() {
        let style = Style {
            notes: "n".into(),
            frame: r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128">{icon}</svg>"#
                .into(),
            colors: Vec::new(),
        };
        let mut draft = Draft::new("Ink", None, Themes::Both, style).unwrap();
        for key in ["firefox", "kitty"] {
            let drawing = Drawing {
                icon: r#"<circle r="9"/>"#.into(),
                ..Drawing::default()
            };
            draft.put(&Key::new(key).unwrap(), key, drawing).unwrap();
        }
        assert_eq!(
            about(&draft, None),
            "2 icons for light and dark · a new set"
        );
        draft.themes = Themes::Dark;
        assert_eq!(
            about(&draft, Some("Glass")),
            "2 icons for the dark theme · to add to Glass"
        );
        let drafts = Drafts::at("/nowhere".into());
        assert_eq!(shots(&drafts, &draft, "firefox").len(), 1);
        assert!(shots(&drafts, &draft, "../firefox").is_empty());
    }

    #[test]
    fn a_wish_for_one_icon_names_it_and_ends_where_the_person_goes_on() {
        assert_eq!(
            anew("Files", "org.gnome.Nautilus", "set glass"),
            "draw the icon of Files (org.gnome.Nautilus) in the set glass anew: "
        );
    }
}
