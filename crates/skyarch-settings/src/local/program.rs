//! llama.cpp, the program that runs the models: offered while it isn't here, with how far it is once it's asked for,
//! and to remove again at the end of the page.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{Label, Orientation, glib};
use skyarch_system::agents::{Agents, Program, said};
use skyarch_ui::{self as ui, Row, Toasts, Tone, Variant};

use super::small;
use crate::pieces::{away, persons, tried, window_of};

const ICON: &str = "lucide-package-symbolic";

thread_local! {
    /// The person was offered it for a model of theirs: once is enough, and the page goes on offering it.
    static OFFERED: Cell<bool> = const { Cell::new(false) };
}

/// Where it stands on the page: first while it is missing, last once it's here.
pub(super) struct ProgramPart {
    agents: Arc<dyn Agents>,
    toasts: Toasts,
    /// Its places on the page.
    first: gtk::Box,
    last: gtk::Box,
    list: gtk::Box,
    row: Row,
    install: gtk::Button,
    remove: gtk::Button,
    stop: gtk::Button,
    bar: gtk::ProgressBar,
    wrong: Label,
    now: RefCell<Option<Program>>,
    /// How many models are here, and how large they are, in words.
    models: RefCell<String>,
}

impl ProgramPart {
    pub(super) fn new(agents: &Arc<dyn Agents>, toasts: &Toasts) -> Rc<ProgramPart> {
        let install = ui::button("Install", Variant::Solid);
        ui::dress(&install, Variant::Solid, ui::Size::Small);
        ui::speak(&install, "Install llama.cpp");
        let remove = small("Remove", "Remove llama.cpp");
        let stop = small("Stop", "Stop installing llama.cpp");
        let bar = ui::progress("How far llama.cpp is");
        let wrong = ui::muted("");
        wrong.add_css_class("ui-error");
        let row = Row::new("llama.cpp", "")
            .with_icon(ICON)
            .with(&install)
            .with(&stop)
            .with(&remove)
            .under(&bar)
            .under(&wrong);
        let list = ui::list();
        list.append(row.root());
        let last = gtk::Box::new(Orientation::Vertical, 12);
        last.append(&ui::heading("The program that runs them"));
        let part = Rc::new(ProgramPart {
            agents: agents.clone(),
            toasts: toasts.clone(),
            first: gtk::Box::new(Orientation::Vertical, 0),
            last,
            list,
            row,
            install,
            remove,
            stop,
            bar,
            wrong,
            now: RefCell::default(),
            models: RefCell::default(),
        });
        part.first.set_visible(false);
        part.last.set_visible(false);
        let act = |button: &gtk::Button, act: fn(&Rc<ProgramPart>)| {
            let this = Rc::downgrade(&part);
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    act(&this);
                }
            });
        };
        act(&part.install, ProgramPart::install);
        act(&part.remove, ProgramPart::ask_to_remove);
        act(&part.stop, ProgramPart::give_up);
        part
    }

    pub(super) fn first(&self) -> &gtk::Box {
        &self.first
    }

    pub(super) fn last(&self) -> &gtk::Box {
        &self.last
    }

    /// Asks how it is.
    pub(super) fn read(self: &Rc<Self>) {
        let (this, agents) = (Rc::downgrade(self), self.agents.clone());
        glib::spawn_future_local(async move {
            let program = away(move || agents.program()).await;
            // Not to be asked: the page says so itself.
            if let (Some(this), Some(Ok(program))) = (this.upgrade(), program) {
                this.show(program);
            }
        });
    }

    /// The daemon tells a change; it is shown, and that it is done said once.
    pub(super) fn told(&self, program: Program) {
        // What went wrong stands in the row.
        let done = program.ended.as_ref().is_some_and(|ended| ended.ok);
        if done && self.list.is_mapped() {
            said_of(&program, &self.toasts);
        }
        self.show(program);
    }

    /// The models that stay when it goes.
    pub(super) fn set_models(&self, count: usize, size: u64) {
        let size = glib::format_size(size);
        *self.models.borrow_mut() = match count {
            0 => String::new(),
            1 => format!(" Your model stays, and takes {size}."),
            n => format!(" Your {n} models stay, and take {size}."),
        };
    }

    /// Whether nothing can run here, as far as that is known.
    pub(super) fn is_missing(&self) -> bool {
        let now = self.now.borrow();
        now.as_ref().is_some_and(|program| !program.installed)
    }

    fn show(&self, program: Program) {
        let busy = program.busy.as_ref();
        // It keeps its place until it is done.
        let last = busy.map_or(program.installed, |busy| busy.removes);
        let (place, other) = match last {
            true => (&self.last, &self.first),
            false => (&self.first, &self.last),
        };
        if self.list.parent().as_ref() != Some(place.upcast_ref()) {
            if self.list.parent().is_some() {
                other.remove(&self.list);
            }
            place.append(&self.list);
        }
        place.set_visible(true);
        other.set_visible(false);

        let (name, detail) = words(&program);
        self.row.set_name(name);
        self.row.set_detail(&detail);
        self.install
            .set_visible(busy.is_none() && !program.installed && program.offered);
        self.remove
            .set_visible(busy.is_none() && program.installed && program.removable);
        ui::set_busy(&self.install, false);
        ui::set_busy(&self.remove, false);
        self.stop.set_visible(busy.is_some_and(|busy| busy.stops));
        self.stop.set_sensitive(true);
        self.bar.set_visible(busy.is_some());
        match busy.and_then(|busy| busy.percent) {
            Some(percent) => self.bar.set_fraction(f64::from(percent) / 100.0),
            None => self.bar.pulse(),
        }
        let why = program.ended.as_ref().map(|ended| sentence(&ended.why));
        let why = why.filter(|why| !why.is_empty() && busy.is_none());
        self.wrong.set_visible(why.is_some());
        self.wrong.set_text(&why.unwrap_or_default());
        *self.now.borrow_mut() = Some(program);
    }

    fn install(self: &Rc<Self>) {
        self.ask(&self.install, |agents| agents.install_program());
    }

    fn give_up(self: &Rc<Self>) {
        self.stop.set_sensitive(false);
        let agents = self.agents.clone();
        let done = tried(self.toasts.clone(), move || agents.stop_program());
        glib::spawn_future_local(done);
    }

    fn ask(
        self: &Rc<Self>,
        button: &gtk::Button,
        what: fn(&dyn Agents) -> Result<(), skyarch_system::Error>,
    ) {
        ui::set_busy(button, true);
        self.wrong.set_visible(false);
        let agents = self.agents.clone();
        let done = tried(self.toasts.clone(), move || what(agents.as_ref()));
        let button = button.clone();
        glib::spawn_future_local(async move {
            // Else what is told of it changes the row.
            if !done.await {
                ui::set_busy(&button, false);
            }
        });
    }

    fn ask_to_remove(self: &Rc<Self>) {
        let Some(parent) = window_of(&self.list) else {
            return;
        };
        let about = format!(
            "No model can run on this computer without it.{}",
            self.models.borrow()
        );
        let this = Rc::downgrade(self);
        persons(ui::confirm(
            &parent,
            "Remove llama.cpp?",
            &about,
            "Remove",
            move || {
                if let Some(this) = this.upgrade() {
                    this.ask(&this.remove, |agents| agents.remove_program());
                }
            },
        ));
    }
}

/// Says what came of installing or removing it, where the row that shows it isn't seen.
pub fn said_of(program: &Program, toasts: &Toasts) {
    let Some(ended) = program.ended.as_ref().filter(|ended| !ended.stopped) else {
        return;
    };
    match (ended.ok, program.installed) {
        (true, true) => toasts.show(
            "llama.cpp is installed. Your models can run now.",
            Tone::Good,
        ),
        (true, false) => toasts.show(
            "llama.cpp is removed. Your models are still here.",
            Tone::Good,
        ),
        (false, _) => toasts.show(&sentence(&ended.why), Tone::Bad),
    }
}

/// The daemon's words as a sentence; the program's name is written small.
fn sentence(why: &str) -> String {
    match why.strip_prefix("llama.cpp") {
        Some(rest) if !rest.ends_with('.') => format!("{why}."),
        Some(_) => why.to_owned(),
        None if why.is_empty() => String::new(),
        None => said(why),
    }
}

/// The row's name, and its quieter line.
fn words(program: &Program) -> (&'static str, String) {
    if let Some(busy) = &program.busy {
        let name = match busy.removes {
            true => "Removing llama.cpp",
            false => "Installing llama.cpp",
        };
        let detail = match busy.about.is_empty() {
            true => busy.words.clone(),
            false => format!("{}. {}", busy.words, busy.about),
        };
        return (name, detail);
    }
    if program.installed {
        let detail = match program.removable {
            true => "It is installed.",
            false => {
                "It is installed, but not as a package of the system, so it can't be removed here."
            }
        };
        return ("llama.cpp", detail.to_owned());
    }
    if program.offered {
        return ("Models need llama.cpp to run", what_it_is(program));
    }
    let detail = "They need llama.cpp, a free program that isn't offered for this computer yet. You can download \
                  models already.";
    ("Models can't run here yet", detail.to_owned())
}

/// `A free program that runs models on this computer. 31 MB to download.`
fn what_it_is(program: &Program) -> String {
    let what = "A free program that runs models on this computer.";
    match program.download {
        Some(bytes) => format!("{what} {} to download.", glib::format_size(bytes)),
        None => what.to_owned(),
    }
}

/// The person took a model on this computer: offers them the program it needs, if that is missing, and once.
pub fn offer(
    widget: &impl IsA<gtk::Widget>,
    agents: &Arc<dyn Agents>,
    toasts: &Toasts,
) -> glib::JoinHandle<()> {
    let window = window_of(widget);
    let (agents, toasts) = (agents.clone(), toasts.clone());
    glib::spawn_future_local(async move {
        if OFFERED.get() {
            return;
        }
        let asked = agents.clone();
        let Some(Ok(program)) = away(move || asked.program()).await else {
            return;
        };
        if program.installed || program.busy.is_some() || OFFERED.replace(true) {
            return;
        }
        let Some(window) = window.filter(|_| program.offered) else {
            toasts.show(
                "It can't run yet: llama.cpp isn't offered for this computer.",
                Tone::Warning,
            );
            return;
        };
        let dialog = persons(ui::Dialog::new(
            &window,
            "Install llama.cpp too?",
            &format!("The model needs it to run. {}", what_it_is(&program)),
        ));
        dialog.add_cancel("Not now");
        let closed = dialog.window().downgrade();
        dialog
            .add_action("Install", Variant::Solid)
            .connect_clicked(move |_| {
                if let Some(window) = closed.upgrade() {
                    window.close();
                }
                let agents = agents.clone();
                glib::spawn_future_local(tried(toasts.clone(), move || agents.install_program()));
            });
        dialog.present();
    })
}

#[cfg(test)]
mod tests {
    use skyarch_system::agents::Busy;

    use super::*;

    #[test]
    fn it_says_plainly_how_it_is() {
        assert_eq!(sentence("llama.cpp isn't here"), "llama.cpp isn't here.");
        let mut program = Program::default();
        assert_eq!(words(&program).0, "Models can't run here yet");
        program.offered = true;
        program.download = Some(31_000_000);
        assert!(words(&program).1.ends_with("MB to download."));
        program.busy = Some(Busy {
            words: "Fetching packages: 40%".into(),
            about: "Downloads 31 MB.".into(),
            ..Busy::default()
        });
        let busy = words(&program);
        assert_eq!(busy.0, "Installing llama.cpp");
        assert_eq!(busy.1, "Fetching packages: 40%. Downloads 31 MB.");
        program.busy = None;
        program.installed = true;
        assert!(words(&program).1.contains("can't be removed here"));
    }
}
