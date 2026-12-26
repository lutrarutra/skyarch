//! Something to download and then to use, one of a list: a speech model, a voice, a language model.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Orientation, glib};

use crate::{Row, Size, Tone, Variant, badge, button, button_with_icon, confirm_button, dress};
use crate::{fold, icon_button, muted, progress, set_busy};

/// How much of it is here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Got {
    No,
    /// While it's downloaded: bytes here, and in all (0 where nobody knows yet).
    Part {
        done: u64,
        total: u64,
    },
    Yes,
}

/// What the person asks of a [`DownloadRow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    Get,
    Stop,
    Use,
    Remove,
}

type Heard = Rc<dyn Fn(Wanted)>;

/// The row: what it is, and the button for what can be done now; while it's downloaded, how far
/// that is. It shows only what it's told: a press changes nothing by itself.
#[derive(Clone)]
pub struct DownloadRow {
    row: Row,
    get: gtk::Button,
    stop: gtk::Button,
    choose: gtk::Button,
    chosen: gtk::Label,
    remove: gtk::Box,
    name: String,
    bar: gtk::ProgressBar,
    said: gtk::Label,
    line: gtk::Box,
    wrong: gtk::Label,
    shown: Rc<Cell<Option<(Got, bool)>>>,
    heard: Rc<RefCell<Option<Heard>>>,
}

impl std::fmt::Debug for DownloadRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DownloadRow")
            .field("name", &self.name)
            .field("shown", &self.shown)
            .finish_non_exhaustive()
    }
}

impl DownloadRow {
    /// `detail` says what is good to know before: its size, its languages.
    pub fn new(name: &str, detail: &str) -> DownloadRow {
        let heard: Rc<RefCell<Option<Heard>>> = Rc::default();
        let asks = |button: &gtk::Button, wanted| {
            let heard = heard.clone();
            button.connect_clicked(move |_| tell(&heard, wanted));
        };
        let get = button_with_icon("lucide-download-symbolic", "Download", Variant::Outline);
        dress(&get, Variant::Outline, Size::Small);
        crate::speak(&get, &format!("Download {name}"));
        asks(&get, Wanted::Get);
        let stop = icon_button("lucide-x-symbolic", &format!("Stop downloading {name}"));
        asks(&stop, Wanted::Stop);
        let choose = button("Use", Variant::Outline);
        dress(&choose, Variant::Outline, Size::Small);
        crate::speak(&choose, &format!("Use {name}"));
        asks(&choose, Wanted::Use);
        let chosen = badge("In use", Tone::Accent);
        let remove = gtk::Box::new(Orientation::Horizontal, 0);
        let bar = progress(&format!("Downloading {name}"));
        let said = muted("");
        // On one line, or the words under the bar.
        let line = fold(&bar, &said);
        let wrong = muted("");
        wrong.add_css_class("ui-error");
        wrong.set_visible(false);
        let row = Row::new(name, detail)
            .with(&chosen)
            .with(&choose)
            .with(&get)
            .with(&stop)
            .with(&remove)
            .under(&line)
            .under(&wrong);
        let made = DownloadRow {
            row,
            get,
            stop,
            choose,
            chosen,
            remove,
            name: name.to_owned(),
            bar,
            said,
            line,
            wrong,
            shown: Rc::default(),
            heard,
        };
        made.show(Got::No, false);
        made
    }

    pub fn root(&self) -> &gtk::Box {
        self.row.root()
    }

    /// The row itself, for an icon or other words.
    pub fn row(&self) -> &Row {
        &self.row
    }

    /// Hears what the person asks for.
    pub fn connect_wanted(&self, heard: impl Fn(Wanted) + 'static) {
        *self.heard.borrow_mut() = Some(Rc::new(heard));
    }

    /// Shows how much of it is here, and whether it's the one in use.
    pub fn show(&self, got: Got, in_use: bool) {
        let before = self.shown.replace(Some((got, in_use)));
        if before == Some((got, in_use)) {
            return;
        }
        let part = matches!(got, Got::Part { .. });
        if let Got::Part { done, total } = got {
            self.said.set_text(&how_far(done, total));
            match total {
                0 => self.bar.pulse(),
                total => self.bar.set_fraction(done as f64 / total as f64),
            }
        }
        self.line.set_visible(part);
        self.stop.set_visible(part);
        self.get.set_visible(got == Got::No);
        self.choose.set_visible(got == Got::Yes && !in_use);
        self.chosen.set_visible(got == Got::Yes && in_use);
        self.remove.set_visible(got == Got::Yes);
        // Made anew each time, or it would still ask whether to remove the one that went.
        let had = matches!(before, Some((Got::Yes, _)));
        if got == Got::Yes && !had {
            crate::clear(&self.remove);
            let heard = self.heard.clone();
            self.remove.append(&confirm_button(
                "lucide-trash-2-symbolic",
                "Remove",
                &format!("Remove {}", self.name),
                move || tell(&heard, Wanted::Remove),
            ));
        }
        if got == Got::No {
            set_busy(&self.get, false);
        } else {
            self.set_error(None);
        }
    }

    /// Why the last download ended early; none to take that back.
    pub fn set_error(&self, wrong: Option<&str>) {
        set_busy(&self.get, false);
        self.wrong.set_text(wrong.unwrap_or_default());
        self.wrong.set_visible(wrong.is_some());
    }

    /// Between the press and the first news of the download.
    pub fn set_starting(&self) {
        set_busy(&self.get, true);
    }
}

fn tell(heard: &RefCell<Option<Heard>>, wanted: Wanted) {
    let heard = heard.borrow().clone();
    if let Some(heard) = heard {
        heard(wanted);
    }
}

fn how_far(done: u64, total: u64) -> String {
    match total {
        0 => glib::format_size(done).to_string(),
        total => format!(
            "{} of {}",
            glib::format_size(done),
            glib::format_size(total)
        ),
    }
}
