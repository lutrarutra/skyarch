//! What several pages need.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};
use skyarch_system::light::Light;
use skyarch_system::{Connection, Error};
use skyarch_ui::{self as ui, Row, Toasts, Tone, Variant};

/// Does `work`, which waits for a service, away from the main loop. None if it panicked.
pub async fn away<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    gio::spawn_blocking(work).await.ok()
}

/// A switch that shows what is true, and tells only what the person did with it.
#[derive(Debug, Clone)]
pub struct Switch {
    switch: gtk::Switch,
    heard: Rc<glib::SignalHandlerId>,
}

impl Switch {
    pub fn new(asked: impl Fn(bool) + 'static) -> Switch {
        let switch = ui::switch();
        let heard = switch.connect_active_notify(move |switch| asked(switch.is_active()));
        Switch {
            switch,
            heard: Rc::new(heard),
        }
    }

    pub fn widget(&self) -> &gtk::Switch {
        &self.switch
    }

    /// Shows `on`, and tells nobody.
    pub fn show(&self, on: bool) {
        self.switch.block_signal(&self.heard);
        self.switch.set_active(on);
        self.switch.unblock_signal(&self.heard);
    }
}

/// Has the shell show its card for a developer agent, by one of its actions. The person says there what is to be made.
pub fn shows(action: &'static str, toasts: &Toasts) {
    asks_shell(action, None, toasts);
}

/// Has the shell do one of its actions, with what it takes.
pub fn asks_shell(action: &'static str, with: Option<String>, toasts: &Toasts) {
    let toasts = toasts.clone();
    let ask = async move {
        let bus = gio::bus_get_future(gio::BusType::Session).await?;
        let with: Vec<glib::Variant> = with.iter().map(|with| with.to_variant()).collect();
        let platform: HashMap<String, glib::Variant> = HashMap::new();
        bus.call_future(
            Some("ai.skyarch.Shell"),
            "/ai/skyarch/Shell",
            "org.freedesktop.Application",
            "ActivateAction",
            Some(&(action, with, platform).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            5000,
        )
        .await
    };
    glib::spawn_future_local(async move {
        if let Err(e) = ask.await {
            eprintln!("skyarch-settings: asking the shell for {action}: {e}");
            toasts.show("The desktop didn't answer.", Tone::Bad);
        }
    });
}
/// The window `widget` is in, for a dialog over it.
pub fn window_of(widget: &impl IsA<gtk::Widget>) -> Option<gtk::Window> {
    widget.root().and_downcast()
}

/// How the title begins of a window that only the person uses: one that lets an agent spend their money or
/// reach a service. skyarchd refuses the agent every window of the settings that has it
/// (its `own::is_shells`).
pub const PERSONS: &str = "Settings: ";

/// Makes `dialog` one that only the person uses. Its title isn't drawn, and its name stays.
pub fn persons(dialog: ui::Dialog) -> ui::Dialog {
    let name = dialog.window().title().unwrap_or_default();
    dialog.window().set_title(Some(&format!("{PERSONS}{name}")));
    dialog
}

/// A page's place: skeletons until it's known what it shows, then the page, or one line that says
/// why there is none.
#[derive(Debug, Clone)]
pub struct Place {
    root: gtk::Stack,
    missing: gtk::Box,
    again: gtk::Button,
}

impl Place {
    pub fn new(page: &impl IsA<gtk::Widget>) -> Place {
        let loading = gtk::Box::new(gtk::Orientation::Vertical, 12);
        for _ in 0..3 {
            loading.append(&ui::skeleton(-1, 48));
        }
        let missing = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let root = gtk::Stack::new();
        // As tall as what it shows.
        root.set_vhomogeneous(false);
        root.add_named(&loading, Some("loading"));
        root.add_named(page, Some("page"));
        root.add_named(&missing, Some("missing"));
        let again = ui::button("Try again", Variant::Outline);
        again.set_halign(gtk::Align::Center);
        Place {
            root,
            missing,
            again,
        }
    }

    /// What asks the service anew, when it didn't answer.
    pub fn connect_again<P: 'static>(&self, page: &Rc<P>, again: impl Fn(&Rc<P>) + 'static) {
        let (page, root) = (Rc::downgrade(page), self.root.downgrade());
        self.again.connect_clicked(move |_| {
            if let (Some(page), Some(root)) = (page.upgrade(), root.upgrade()) {
                root.set_visible_child_name("loading");
                again(&page);
            }
        });
    }

    pub fn root(&self) -> &gtk::Widget {
        self.root.upcast_ref()
    }

    pub fn show_page(&self) {
        self.root.set_visible_child_name("page");
    }

    pub fn show_error(&self, icon: &str, error: &Error) {
        self.show_missing(icon, &error.to_string());
        if matches!(error, Error::Silent(_)) {
            self.missing.append(&self.again);
        }
    }

    pub fn show_missing(&self, icon: &str, why: &str) {
        ui::clear(&self.missing);
        self.missing.append(&ui::nothing(icon, why));
        self.root.set_visible_child_name("missing");
    }
}

/// Something that goes on for as long as this is kept.
#[derive(Debug)]
pub struct Following(glib::JoinHandle<()>);

impl Drop for Following {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Hands `page` everything that is heard, while both are there.
pub fn follow<P: 'static, T: 'static>(
    page: &Rc<P>,
    heard: async_channel::Receiver<T>,
    show: impl Fn(&Rc<P>, T) + 'static,
) -> Following {
    let page = Rc::downgrade(page);
    keep(async move {
        while let Ok(now) = heard.recv().await {
            let Some(page) = page.upgrade() else { return };
            show(&page, now);
        }
    })
}

pub fn keep(work: impl Future<Output = ()> + 'static) -> Following {
    Following(glib::spawn_future_local(work))
}

type Set = Box<dyn Fn(u32, bool) -> Pin<Box<dyn Future<Output = bool>>>>;

/// A slider of a percentage that a service keeps. While it's moved, the service is told the latest
/// place and never two at once; what the service says in the meantime doesn't pull it back.
pub struct Percent {
    root: gtk::Box,
    scale: gtk::Scale,
    heard: RefCell<Option<glib::SignalHandlerId>>,
    said: gtk::Label,
    set: Set,
    /// What the service last said.
    now: Cell<u32>,
    /// Where it was moved to since the last time the service was told.
    next: Cell<Option<u32>>,
    busy: Cell<bool>,
    /// While a pointer holds the slider.
    held: Cell<bool>,
    /// Whether the service was told something since it was taken hold of.
    begun: Cell<bool>,
}

impl Percent {
    /// Named `spoken`, from `least` to 100. `set` tells the service, and gives whether that
    /// worked; its second argument is true for the first of one movement: what is moved then is
    /// what the rest of it is about, even if something else is plugged in meanwhile.
    pub fn new<Told: Future<Output = bool> + 'static>(
        spoken: &str,
        least: u32,
        set: impl Fn(u32, bool) -> Told + 'static,
    ) -> Rc<Percent> {
        let scale = ui::slider(spoken, (f64::from(least), 100.0), 1.0);
        let said = ui::muted("");
        said.set_width_chars(5);
        said.set_xalign(1.0);
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        root.append(&scale);
        root.append(&said);
        let percent = Rc::new(Percent {
            root,
            scale,
            heard: RefCell::default(),
            said,
            set: Box::new(move |to, first| Box::pin(set(to, first))),
            now: Cell::new(0),
            next: Cell::new(None),
            busy: Cell::new(false),
            held: Cell::new(false),
            begun: Cell::new(false),
        });
        let this = Rc::downgrade(&percent);
        // It only looks on: the slider's own gesture would end another before the release.
        let pointer = gtk::EventControllerLegacy::new();
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        pointer.connect_event(move |_, event| {
            use gtk::gdk::EventType;
            let held = match event.event_type() {
                EventType::ButtonPress | EventType::TouchBegin => true,
                EventType::ButtonRelease | EventType::TouchEnd | EventType::TouchCancel => false,
                _ => return glib::Propagation::Proceed,
            };
            if let Some(percent) = this.upgrade() {
                percent.held.set(held);
                // What the service says of the last of it is still on its way.
                let this = this.clone();
                glib::timeout_add_local_once(Duration::from_millis(400), move || {
                    if let Some(this) = this.upgrade() {
                        this.settle();
                    }
                });
            }
            glib::Propagation::Proceed
        });
        percent.scale.add_controller(pointer);
        let this = Rc::downgrade(&percent);
        let heard = percent.scale.connect_value_changed(move |scale| {
            if let Some(this) = this.upgrade() {
                let to = scale.value().round().max(0.0) as u32;
                this.say(to);
                this.next.set(Some(to));
                this.tell();
            }
        });
        *percent.heard.borrow_mut() = Some(heard);
        percent
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Shows what the service says.
    pub fn show(&self, now: u32) {
        self.now.set(now);
        self.settle();
    }

    /// Ends the movement once nobody holds the slider and the service was told all of it, and
    /// shows what the service says.
    fn settle(&self) {
        if !self.busy.get() && !self.held.get() {
            self.begun.set(false);
            self.put(self.now.get());
        }
    }

    fn put(&self, to: u32) {
        let heard = self.heard.borrow();
        if let Some(heard) = heard.as_ref() {
            self.scale.block_signal(heard);
            self.scale.set_value(f64::from(to));
            self.scale.unblock_signal(heard);
        }
        self.say(to);
    }

    fn say(&self, percent: u32) {
        self.said.set_text(&format!("{percent} %"));
    }

    fn tell(self: &Rc<Self>) {
        if self.busy.replace(true) {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            let mut worked = true;
            while let Some(to) = this.next.take() {
                worked = (this.set)(to, !this.begun.replace(true)).await;
                // What the service says of it comes a moment later.
                glib::timeout_future(Duration::from_millis(if worked { 60 } else { 0 })).await;
            }
            this.busy.set(false);
            if worked {
                // The service's word may still be on its way: it settles this.
                if !this.held.get() {
                    this.begun.set(false);
                }
            } else {
                this.put(this.now.get());
                this.settle();
            }
        });
    }
}

impl std::fmt::Debug for Percent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Percent")
            .field("now", &self.now)
            .finish_non_exhaustive()
    }
}

/// A box's children, each made anew only when what it shows changed: a press or the focus isn't lost
/// to a change of another row.
#[derive(Debug)]
pub struct Rows<T> {
    list: gtk::Box,
    shown: RefCell<Vec<(T, gtk::Widget)>>,
}

impl<T: PartialEq> Rows<T> {
    /// The rows of a list.
    pub fn new() -> Rows<T> {
        Rows::of(ui::list())
    }

    pub fn of(list: gtk::Box) -> Rows<T> {
        Rows {
            list,
            shown: RefCell::default(),
        }
    }

    /// Makes all of them anew the next time: what they show isn't true.
    pub fn doubt(&self) {
        for (_, widget) in self.shown.take() {
            self.list.remove(&widget);
        }
    }

    pub fn list(&self) -> &gtk::Box {
        &self.list
    }

    pub fn show(&self, items: Vec<T>, make: impl Fn(&T) -> gtk::Widget) {
        let mut before = self.shown.take();
        let mut now: Vec<(T, gtk::Widget)> = Vec::new();
        for item in items {
            let widget = match before.iter().position(|(shown, _)| *shown == item) {
                Some(at) => before.swap_remove(at).1,
                None => {
                    let widget = make(&item);
                    self.list.append(&widget);
                    widget
                }
            };
            now.push((item, widget));
        }
        for (_, gone) in before {
            self.list.remove(&gone);
        }
        let mut above: Option<&gtk::Widget> = None;
        for (_, widget) in &now {
            if widget.prev_sibling().as_ref() != above {
                self.list.reorder_child_after(widget, above);
            }
            above = Some(widget);
        }
        self.shown.replace(now);
    }
}

/// Asks a service for something, away from the main loop, and gives whether that worked; what
/// didn't is a toast.
pub async fn tried(
    toasts: Toasts,
    work: impl FnOnce() -> Result<(), Error> + Send + 'static,
) -> bool {
    match away(work).await {
        Some(Ok(())) => true,
        Some(Err(error)) => {
            toasts.show(&error.to_string(), Tone::Bad);
            false
        }
        None => false,
    }
}

/// A line that warns while there is something to warn of.
#[derive(Debug, Default)]
pub struct Warning {
    root: gtk::Box,
    said: RefCell<String>,
}

impl Warning {
    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Says it; nothing to say, and it's gone.
    pub fn show(&self, words: &str) {
        if self.said.replace(words.to_owned()) != words {
            ui::clear(&self.root);
            if !words.is_empty() {
                self.root.append(&ui::notice(words, Tone::Warning));
            }
        }
        self.root.set_visible(!words.is_empty());
    }
}

/// The button that leaves what a page is about to the person's own Hyprland config again; it's there
/// only while skyarch keeps something about it.
pub fn forget_button(about: &str, forget: impl Fn() + 'static) -> gtk::Button {
    let button = ui::button("Forget what was chosen here", Variant::Outline);
    button.set_halign(gtk::Align::Start);
    button.set_visible(false);
    let about = format!("Your own Hyprland config decides about {about} again.");
    let forget = Rc::new(forget);
    button.connect_clicked(move |button| {
        let Some(parent) = window_of(button) else {
            return;
        };
        let forget = forget.clone();
        ui::confirm(
            &parent,
            "Forget what was chosen here?",
            &about,
            "Forget",
            move || forget(),
        );
    });
    button
}
/// How often it's read how bright a light is: nothing tells, and the keyboard changes it too.
const LOOK_AT_LIGHT: Duration = Duration::from_secs(2);

/// Appends how bright one of the computer's lights is to `page`, by this name and icon; nothing on a computer
/// that `find` finds none on.
pub fn light_row(
    page: &gtk::Box,
    toasts: &Toasts,
    (name, icon): (&'static str, &'static str),
    find: fn() -> Option<Light>,
) -> Following {
    let part = ui::list();
    part.set_visible(false);
    page.append(&part);
    let toasts = toasts.clone();
    keep(async move {
        let found = away(move || Some((find()?, Connection::system().ok()?))).await;
        let Some(Some((light, bus))) = found else {
            return;
        };
        let setting = light.clone();
        let percent = Percent::new(name, 0, move |to, _| {
            let (light, bus) = (setting.clone(), bus.clone());
            tried(toasts.clone(), move || light.set(&bus, to))
        });
        part.append(
            Row::new(name, "")
                .with_icon(icon)
                .with(percent.root())
                .root(),
        );
        loop {
            // Not while nobody sees it.
            if !part.is_visible() || part.is_mapped() {
                let light = light.clone();
                if let Some(Ok(now)) = away(move || light.percent()).await {
                    percent.show(now);
                    part.set_visible(true);
                }
            }
            glib::timeout_future(LOOK_AT_LIGHT).await;
        }
    })
}
