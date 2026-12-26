//! The speech models, or the voices: what is here, what can be downloaded, which one is used.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gtk::glib;
use gtk::prelude::*;
use skyarch_system::voice::{Model, Told, Voice};
use skyarch_ui::{self as ui, DownloadRow, Got, Toasts, Wanted};

use crate::pieces::{away, tried};

/// The list. It shows what it's told; what the person asks goes to the daemon.
pub struct Downloads {
    root: gtk::Box,
    voice: Arc<dyn Voice>,
    toasts: Toasts,
    /// The setting that chooses one: `model` or `voice`.
    setting: &'static str,
    rows: RefCell<Vec<Shown>>,
    /// Those that ended before it was known whose they are: one that fails at once does before the
    /// daemon has given its number. Empty while none is asked for.
    ended: RefCell<Vec<(u32, bool, String)>>,
    /// How many are asked for and have no number yet.
    asking: Cell<u32>,
}

#[derive(Clone)]
struct Shown {
    model: Model,
    row: DownloadRow,
    /// Its download, also for a moment after it ended: why it failed is said under its row.
    job: Option<u32>,
}

impl std::fmt::Debug for Downloads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Downloads")
            .field("setting", &self.setting)
            .finish_non_exhaustive()
    }
}

impl Downloads {
    pub fn new(setting: &'static str, voice: &Arc<dyn Voice>, toasts: &Toasts) -> Rc<Downloads> {
        Rc::new(Downloads {
            root: ui::list(),
            voice: voice.clone(),
            toasts: toasts.clone(),
            setting,
            rows: RefCell::default(),
            ended: RefCell::default(),
            asking: Cell::default(),
        })
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    pub fn show(self: &Rc<Self>, models: &[Model]) {
        // The rows stay while they are of the same models, so that no press or focus is lost.
        let same = {
            let rows = self.rows.borrow();
            rows.iter()
                .map(|shown| &shown.model.id)
                .eq(models.iter().map(|model| &model.id))
        };
        if !same {
            ui::clear(&self.root);
            let made = models.iter().map(|model| Shown {
                model: model.clone(),
                row: self.row(model),
                job: None,
            });
            *self.rows.borrow_mut() = made.collect();
        }
        self.root.set_visible(!models.is_empty());
        for (shown, model) in self.rows.borrow_mut().iter_mut().zip(models) {
            match model.job {
                _ if model.downloaded => shown.row.show(Got::Yes, model.chosen),
                // How far it is comes with its progress.
                Some(_) if shown.model.job == model.job => {}
                Some(_) => shown.row.show(
                    Got::Part {
                        done: 0,
                        total: model.size,
                    },
                    false,
                ),
                None => shown.row.show(Got::No, false),
            }
            shown.job = model.job.or(shown.job);
            shown.model = model.clone();
        }
    }

    /// The news of a download.
    pub fn told(&self, told: &Told) {
        let of = |job: u32| {
            let rows = self.rows.borrow();
            let shown = rows.iter().find(|shown| shown.job == Some(job));
            shown.map(|shown| shown.row.clone())
        };
        match told {
            Told::Progress { job, done, total } => {
                if let Some(row) = of(*job) {
                    let (done, total) = (*done, *total);
                    row.show(Got::Part { done, total }, false);
                }
            }
            Told::Done { job, ok, message } => {
                let known = self.end(*job, *ok, message);
                if !known && self.asking.get() > 0 {
                    self.ended.borrow_mut().push((*job, *ok, message.clone()));
                }
            }
            _ => {}
        }
    }

    /// Shows that a download is over, if it's of one here.
    fn end(&self, job: u32, ok: bool, message: &str) -> bool {
        let row = {
            let mut rows = self.rows.borrow_mut();
            let Some(shown) = rows.iter_mut().find(|shown| shown.job == Some(job)) else {
                return false;
            };
            shown.job = None;
            shown.row.clone()
        };
        if ok {
            // That it's here comes with the list.
            row.set_error(None);
        } else {
            row.show(Got::No, false);
            row.set_error(Some(message));
        }
        true
    }

    /// Asks for one, and follows it by the number the daemon gives it.
    async fn get(self: Rc<Self>, id: String) {
        self.asking.set(self.asking.get() + 1);
        let (voice, wanted) = (self.voice.clone(), id.clone());
        let asked = away(move || voice.download(&wanted)).await;
        self.asking.set(self.asking.get() - 1);
        let ended = {
            let mut rows = self.rows.borrow_mut();
            let shown = rows.iter_mut().find(|shown| shown.model.id == id);
            match (shown, &asked) {
                (Some(shown), Some(Ok(job))) => {
                    shown.job = Some(*job);
                    let ended = self.ended.borrow();
                    ended.iter().find(|(ended, ..)| ended == job).cloned()
                }
                (Some(shown), Some(Err(error))) => {
                    shown.row.set_error(Some(&error.to_string()));
                    None
                }
                (Some(shown), None) => {
                    shown.row.set_error(None);
                    None
                }
                (None, _) => None,
            }
        };
        if self.asking.get() == 0 {
            self.ended.borrow_mut().clear();
        }
        if let Some((job, ok, message)) = ended {
            self.end(job, ok, &message);
        }
    }

    fn row(self: &Rc<Self>, model: &Model) -> DownloadRow {
        let row = DownloadRow::new(&model.name, &about(model));
        let (this, id) = (Rc::downgrade(self), model.id.clone());
        row.connect_wanted(move |wanted| {
            if let Some(this) = this.upgrade() {
                this.wanted(&id, wanted);
            }
        });
        self.root.append(row.root());
        row
    }

    fn wanted(self: &Rc<Self>, id: &str, wanted: Wanted) {
        let found = {
            let rows = self.rows.borrow();
            rows.iter().find(|shown| shown.model.id == id).cloned()
        };
        let Some(shown) = found else { return };
        let (voice, id) = (self.voice.clone(), id.to_owned());
        let setting = self.setting;
        let work: Box<dyn FnOnce() -> _ + Send> = match wanted {
            Wanted::Get => {
                shown.row.set_error(None);
                shown.row.set_starting();
                glib::spawn_future_local(self.clone().get(id));
                return;
            }
            Wanted::Stop => {
                let Some(job) = shown.model.job else { return };
                Box::new(move || voice.cancel_download(job))
            }
            Wanted::Use => Box::new(move || voice.set(setting, &id)),
            Wanted::Remove => Box::new(move || voice.remove(&id)),
        };
        glib::spawn_future_local(tried(self.toasts.clone(), work));
    }
}

/// What is good to know before downloading it.
fn about(model: &Model) -> String {
    let size = glib::format_size(model.size);
    let english = match model.languages.as_slice() {
        [only] if only == "en" => "English only",
        _ => "",
    };
    [&model.about, size.as_str(), english, &model.licence]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}
