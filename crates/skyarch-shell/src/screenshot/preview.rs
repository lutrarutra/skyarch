//! What was taken, small, in a corner for a few seconds: a click opens it, it can be dragged into another application, or
//! deleted. It says whether it was copied and saved. It goes into a corner where none of skyarch's cards is, and where
//! there is none, under them.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, Label, Orientation, gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_hypr::{Instance, Layer as There, SCREENSHOT};
use skyarch_ui::{icon_button, speak};

use crate::cover::Look;
use crate::tasks::Tasks;

/// How long it stays, unless the pointer is on it.
const STAYS: Duration = Duration::from_secs(3);
/// What couldn't be done is to be read.
const STAYS_REFUSED: Duration = Duration::from_secs(12);
const LOOK: Duration = Duration::from_millis(200);
/// The most room its picture takes, and how far it is from the edges, in layout pixels.
const LARGEST: (i32, i32) = (232, 160);
const MARGIN: i32 = 16;

/// A corner: at the right, and at the bottom. In the order they are tried.
type Corner = (bool, bool);
const CORNERS: [Corner; 4] = [(false, true), (true, true), (false, false), (true, false)];

pub struct Preview {
    tasks: Rc<Tasks>,
    window: ApplicationWindow,
    card: gtk::Box,
    open: gtk::Button,
    picture: gtk::Picture,
    words: Label,
    delete: gtk::Button,
    file: RefCell<Option<PathBuf>>,
    png: RefCell<Option<glib::Bytes>>,
    /// The monitor it is on: its place in the layout.
    monitor: RefCell<Option<gdk::Monitor>>,
    until: Cell<Instant>,
    /// The pointer came onto it, or moves on it. Where it only happened to be, it holds nothing.
    held: Cell<bool>,
    /// Where the pointer was when it came to be on it.
    entered: Cell<Option<(f64, f64)>>,
    dragged: Cell<bool>,
    looking: Cell<bool>,
    gone: RefCell<Option<Box<dyn Fn()>>>,
}

impl Preview {
    pub fn new(app: &Application, tasks: &Rc<Tasks>) -> Rc<Preview> {
        let window = ApplicationWindow::new(app);
        window.add_css_class("screenshot");
        window.set_title(Some("skyarch screenshot"));
        window.init_layer_shell();
        window.set_namespace(Some(&format!("{SCREENSHOT}-preview")));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_default_size(1, 1);
        let card = gtk::Box::new(Orientation::Vertical, 8);
        card.add_css_class("screenshot-card");
        let picture = gtk::Picture::new();
        picture.set_can_shrink(true);
        picture.set_content_fit(gtk::ContentFit::Contain);
        let open = gtk::Button::new();
        open.set_child(Some(&picture));
        open.add_css_class("picture");
        open.set_halign(gtk::Align::Center);
        card.append(&open);
        let row = gtk::Box::new(Orientation::Horizontal, 8);
        let words = Label::new(None);
        words.set_hexpand(true);
        words.set_xalign(0.0);
        words.set_wrap(true);
        words.set_width_chars(18);
        words.set_max_width_chars(28);
        row.append(&words);
        let delete = icon_button("lucide-trash-2-symbolic", "Move it to the trash");
        row.append(&delete);
        card.append(&row);
        window.set_child(Some(&card));

        let preview = Rc::new(Preview {
            tasks: tasks.clone(),
            window,
            card,
            open,
            picture,
            words,
            delete,
            file: RefCell::default(),
            png: RefCell::default(),
            monitor: RefCell::default(),
            until: Cell::new(Instant::now()),
            held: Cell::default(),
            entered: Cell::default(),
            dragged: Cell::default(),
            looking: Cell::default(),
            gone: RefCell::default(),
        });
        preview.connect();
        preview
    }

    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.open.connect_clicked(move |_| {
            let Some(preview) = weak.upgrade() else {
                return;
            };
            let file = preview.file.borrow().clone();
            if let Some(file) = file {
                preview.tasks.open_file(&file, false, false);
                preview.hide();
            }
        });
        let weak = Rc::downgrade(self);
        self.delete.connect_clicked(move |_| {
            if let Some(preview) = weak.upgrade() {
                preview.delete();
            }
        });
        let pointer = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        pointer.connect_enter(move |_, x, y| {
            if let Some(preview) = weak.upgrade() {
                preview.entered.set(Some((x, y)));
            }
        });
        let weak = Rc::downgrade(self);
        pointer.connect_motion(move |_, x, y| {
            if let Some(preview) = weak.upgrade()
                && preview.entered.get() != Some((x, y))
            {
                preview.held.set(true);
            }
        });
        let weak = Rc::downgrade(self);
        pointer.connect_leave(move |_| {
            if let Some(preview) = weak.upgrade() {
                preview.held.set(false);
                let least = Instant::now() + STAYS / 3;
                preview.until.set(preview.until.get().max(least));
            }
        });
        self.card.add_controller(pointer);

        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::COPY);
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        drag.connect_prepare(move |_, _, _| weak.upgrade()?.content());
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |drag, _| {
            if let Some(preview) = weak.upgrade() {
                preview.dragged.set(true);
                let small = gtk::WidgetPaintable::new(Some(&preview.picture)).current_image();
                drag.set_icon(Some(&small), 0, 0);
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            if let Some(preview) = weak.upgrade() {
                preview.dragged.set(false);
                preview.hide();
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_cancel(move |_, _, _| {
            if let Some(preview) = weak.upgrade() {
                preview.dragged.set(false);
                preview.until.set(Instant::now() + STAYS);
            }
            false
        });
        self.open.add_controller(drag);
    }

    /// Calls `gone` each time it goes off the screen: what it lay over can be read.
    pub fn connect_gone(&self, gone: impl Fn() + 'static) {
        *self.gone.borrow_mut() = Some(Box::new(gone));
    }

    /// What is given where it is dropped: the file, and the picture for who takes that.
    fn content(&self) -> Option<gdk::ContentProvider> {
        let png = self.png.borrow().clone()?;
        let picture = gdk::ContentProvider::for_bytes("image/png", &png);
        let Some(file) = &*self.file.borrow() else {
            return Some(picture);
        };
        let files = gdk::FileList::from_array(&[gio::File::for_path(file)]);
        let file = gdk::ContentProvider::for_value(&files.to_value());
        Some(gdk::ContentProvider::new_union(&[file, picture]))
    }

    /// Shows what was taken on `monitor`, before it is a file.
    pub fn show(self: &Rc<Self>, taken: &gdk::Texture, monitor: Option<gdk::Monitor>) {
        self.file.take();
        self.png.take();
        let (width, height) = small((taken.width(), taken.height()));
        self.picture.set_paintable(Some(taken));
        self.picture.set_size_request(width, height);
        self.open.set_visible(true);
        self.open.set_sensitive(false);
        self.delete.set_visible(false);
        self.words.remove_css_class("refused");
        self.words.set_text("One moment…");
        self.present(monitor, STAYS);
    }

    /// The picture as `png`: whether it is on the clipboard, and its file, or why there is none.
    pub fn done(self: &Rc<Self>, png: &glib::Bytes, copied: bool, saved: Result<PathBuf, String>) {
        self.png.replace(Some(png.clone()));
        let words = match (copied, &saved) {
            (true, Ok(_)) => "Copied to clipboard".to_owned(),
            (true, Err(why)) => format!("Copied, but not saved: {why}"),
            (false, Ok(_)) => "Saved, but not copied".to_owned(),
            (false, Err(why)) => format!("Neither copied nor saved: {why}"),
        };
        self.words.set_text(&words);
        let refused = saved.is_err() || !copied;
        if refused {
            self.words.add_css_class("refused");
        }
        speak(
            &self.open,
            match saved {
                Ok(_) => "Open the screenshot",
                Err(_) => "The screenshot",
            },
        );
        self.open.set_sensitive(true);
        self.delete.set_visible(saved.is_ok());
        *self.file.borrow_mut() = saved.ok();
        self.window.announce(
            &format!("Screenshot. {words}"),
            gtk::AccessibleAnnouncementPriority::Medium,
        );
        let stays = if refused { STAYS_REFUSED } else { STAYS };
        self.until.set(Instant::now() + stays);
        self.place();
    }

    /// Nothing was taken, and why.
    pub fn refuse(self: &Rc<Self>, why: &str) {
        self.file.take();
        self.png.take();
        self.picture.set_paintable(gdk::Paintable::NONE);
        self.open.set_visible(false);
        self.delete.set_visible(false);
        let words = format!("No screenshot: {why}");
        self.words.add_css_class("refused");
        self.words.set_text(&words);
        self.present(None, STAYS_REFUSED);
        self.window
            .announce(&words, gtk::AccessibleAnnouncementPriority::High);
    }

    fn present(self: &Rc<Self>, monitor: Option<gdk::Monitor>, stays: Duration) {
        self.window.set_monitor(monitor.as_ref());
        self.monitor.replace(monitor);
        self.held.set(false);
        self.until.set(Instant::now() + stays);
        self.window.set_default_size(1, 1);
        self.place();
        self.window.present();
        if self.looking.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(LOOK, move || {
            let Some(preview) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let stays =
                preview.held.get() || preview.dragged.get() || Instant::now() < preview.until.get();
            if preview.window.is_visible() && stays {
                return glib::ControlFlow::Continue;
            }
            preview.looking.set(false);
            preview.hide();
            glib::ControlFlow::Break
        });
    }

    /// Takes it away: the file and the clipboard stay.
    pub fn hide(&self) {
        // A drag ends with its window.
        if self.dragged.get() || !self.window.is_visible() {
            return;
        }
        self.window.set_visible(false);
        self.picture.set_paintable(gdk::Paintable::NONE);
        self.png.take();
        if let Some(gone) = self.gone.borrow().as_ref() {
            gone();
        }
    }

    /// Goes if it lies over some of the approval, and says whether it did.
    pub fn uncover(&self, look: Option<&Look>) -> bool {
        crate::cover::uncover(look, &self.window, &self.card, || self.hide())
    }

    /// The shell's cards may be elsewhere now.
    pub fn room_changed(&self) {
        if self.window.is_visible() {
            self.place();
        }
    }

    fn place(&self) {
        let layers = Instance::find().and_then(|hyprland| hyprland.layers());
        let monitor = self.monitor.borrow();
        let on = monitor.as_ref().map(|monitor| monitor.geometry());
        let (_, size, _, _) = self.card.measure(Orientation::Horizontal, -1);
        let (_, high, _, _) = self.card.measure(Orientation::Vertical, size);
        let free = on.zip(layers.ok()).map(|(on, layers)| {
            let on = [on.x(), on.y(), on.width(), on.height()];
            free_corner(on, [size, high], &layers)
        });
        // Where it isn't known what is there, it goes under the cards as well.
        let corner = free.flatten();
        let layer = if corner.is_some() || self.monitor.borrow().is_none() {
            Layer::Overlay
        } else {
            Layer::Top
        };
        let (right, bottom) = corner.unwrap_or(CORNERS[0]);
        self.window.set_layer(layer);
        for (edge, here) in [
            (Edge::Right, right),
            (Edge::Left, !right),
            (Edge::Bottom, bottom),
            (Edge::Top, !bottom),
        ] {
            self.window.set_anchor(edge, here);
            self.window.set_margin(edge, if here { MARGIN } else { 0 });
        }
    }

    fn delete(self: &Rc<Self>) {
        let Some(file) = self.file.borrow().clone() else {
            return;
        };
        match gio::File::for_path(file).trash(gio::Cancellable::NONE) {
            Ok(()) => self.hide(),
            Err(e) => {
                self.words.add_css_class("refused");
                self.words
                    .set_text(&format!("Not deleted: {}", e.message()));
                self.until.set(Instant::now() + STAYS_REFUSED);
            }
        }
    }
}

/// How large a picture of this size is shown: never larger than it is.
fn small((width, height): (i32, i32)) -> (i32, i32) {
    let fits = |length: i32, most: i32| f64::from(most) / f64::from(length.max(1));
    let by = fits(width, LARGEST.0).min(fits(height, LARGEST.1)).min(1.0);
    let to = |length: i32| ((f64::from(length) * by).round() as i32).max(1);
    (to(width), to(height))
}

/// The first corner of the monitor at `on` where something of that `size` lies over none of skyarch's cards.
fn free_corner(on: [i32; 4], [width, height]: [i32; 2], layers: &[There]) -> Option<Corner> {
    // The bar leaves room by itself, and these are no cards.
    let left_out = |layer: &There| {
        !layer.over_windows()
            || !layer.namespace.starts_with("skyarch-")
            || layer.namespace.starts_with(SCREENSHOT)
            || [
                "skyarch-bar",
                skyarch_hypr::LEVEL,
                skyarch_hypr::AGENT_POINTER,
            ]
            .contains(&layer.namespace.as_str())
    };
    let cards: Vec<&There> = layers.iter().filter(|layer| !left_out(layer)).collect();
    CORNERS.into_iter().find(|(right, bottom)| {
        // With the bar's room beside it.
        let room = 2 * MARGIN + 40;
        let x = if *right {
            on[0] + on[2] - width - room
        } else {
            on[0]
        };
        let y = if *bottom {
            on[1] + on[3] - height - room
        } else {
            on[1]
        };
        let over = |card: &&There| {
            let ([left, top], [wide, high]) = (card.at, card.size);
            left < x + width + room && x < left + wide && top < y + height + room && y < top + high
        };
        !cards.iter().any(over)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_made_small_but_not_large() {
        assert_eq!(small((3456, 2160)), (232, 145));
        assert_eq!(small((100, 1600)), (10, 160));
        assert_eq!(small((40, 30)), (40, 30));
    }

    #[test]
    fn it_lies_over_none_of_the_cards() {
        let card = |namespace: &str, at, size| There {
            monitor: "eDP-1".into(),
            level: 3,
            at,
            size,
            namespace: namespace.into(),
            pid: 1,
        };
        let on = [0, 0, 1728, 1080];
        let corner = |layers: &[There]| free_corner(on, [250, 200], layers);
        let progress = card("skyarch-progress", [1352, 700], [360, 364]);
        let bar = card("skyarch-bar", [0, 0], [1728, 39]);
        let conversation = card("skyarch-conversation", [100, 400], [720, 660]);
        assert_eq!(
            corner(&[bar.clone(), progress.clone()]),
            Some((false, true))
        );
        // The bottom is taken on both sides.
        let both = [bar, progress, conversation.clone()];
        assert_eq!(corner(&both), Some((false, false)));
        let everywhere = card("skyarch-approval", [0, 0], [1728, 1080]);
        assert_eq!(corner(&[everywhere]), None);
        // On another monitor they are in nobody's way.
        let beside = [1728, 0, 1920, 1080];
        assert_eq!(
            free_corner(beside, [250, 200], &[conversation]),
            Some((false, true))
        );
    }
}
