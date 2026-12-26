//! The user's own screenshots, as on a Mac: the whole screen at once, an area they draw, a window they click, and a bar to
//! choose among these, with a timer. What is taken is copied, saved in Pictures/Screenshots, and shows for a few seconds
//! in a corner (`preview.rs`).
//!
//! The screen is frozen first: the daemon takes it as it is at that moment, with the menus that are open (`client.rs`),
//! and what is chosen on is that picture, over each monitor. So nothing of this is ever in one. A window comes alone and
//! whole, as it was then, whatever covers it.
//!
//! It is the user's tool. A key begins it, which Hyprland tells of (`skyarch.lua`), or the entry in the Apps menu; there is no
//! action for it on the bus and no option of this program, so that no other one begins it by those. The agent's keys never
//! reach Hyprland's bindings, it is refused clicks on all that is the shell's, and a click right after one of its own
//! doesn't count here (`Take`). While the screen is frozen, the agents go on as behind the map of all workspaces.
//!
//! Like the veil that an application's picture is drawn on, it takes the keyboard from the conversation's card and closes
//! the Apps menu ([`Screenshots::connect_veiled`]), and a yes to an approval that it covers takes it away instead.

mod area;
mod bar;
mod client;
mod preview;
mod stage;
mod taken;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::thread;
use std::time::Duration;

use gtk::graphene::Rect;
use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, Orientation, gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use skyarch_apps::App;
use skyarch_hypr::{Event, SCREENSHOT};
use skyarch_ui::{Variant, button};

use self::area::{Area, Grip, Offered, Way, next_window, window_at};
use self::bar::{Bar, Kind, Press, TIMERS};
use self::client::{Frozen, Which};
use self::preview::Preview;
use self::stage::{Stage, View};
use self::taken::Pixels;
use crate::cover::Look;
use crate::password;
use crate::picture;
use crate::shortcuts;
use crate::tasks::Tasks;

/// Its entry in the Apps menu.
pub const ENTRY: &str = "ai.skyarch.Screenshot";
/// What was taken last is kept under this.
const KIND: &str = "screenshot-kind";
/// A drag less far than this, in layout pixels, is a click.
const SMALLEST: f64 = 4.0;
/// How far the edges of an area can be taken hold of, and how far an arrow key goes, in layout pixels.
const REACH: f64 = 8.0;
const STEP: f64 = 10.0;
/// What the Apps menu takes to be off the screen.
const MENU_GONE: Duration = Duration::from_millis(300);

/// What the user asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// The whole screen, at once.
    Screen,
    /// An area, taken as the button is let go, or a window.
    Area,
    /// The bar, to choose.
    Menu,
}

impl Ask {
    /// What a key asked for, if `event` tells of one.
    pub fn of(event: &Event) -> Option<Ask> {
        let Event::Other { name, data } = event else {
            return None;
        };
        let what = data.strip_prefix("skyarch-screenshot ")?;
        match (name.as_str(), what) {
            ("custom", "screen") => Some(Ask::Screen),
            ("custom", "area") => Some(Ask::Area),
            ("custom", "menu") => Some(Ask::Menu),
            _ => None,
        }
    }
}

/// The entry in the Apps menu, for no other program: it has no command.
pub fn entry() -> App {
    let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
    App {
        id: ENTRY.into(),
        path: PathBuf::new(),
        name: "Screenshot".into(),
        generic_name: shortcuts::said("screenshot-menu"),
        exec: String::new(),
        exec_template: String::new(),
        new_window: None,
        one_window: false,
        mime_types: Vec::new(),
        categories: words(&["Utility"]),
        keywords: words(&["screen", "capture", "picture", "snip", "print", "grab"]),
        startup_wm_class: None,
        icon: Some("lucide-camera-symbolic".into()),
        no_display: false,
        terminal: false,
    }
}

/// What is taken, once it is known.
#[derive(Debug, Clone, PartialEq)]
enum Target {
    Screen(String),
    Area(String, Area),
    /// With the monitor that shows it.
    Window(Offered, String),
}

impl Target {
    fn monitor(&self) -> &str {
        match self {
            Target::Screen(on) | Target::Area(on, _) | Target::Window(_, on) => on,
        }
    }

    /// It out of the frozen screens, or `window` where it is one alone.
    fn cut(&self, screens: &[(String, Pixels)], window: Option<Pixels>) -> Option<Pixels> {
        let screen = |on: &str| screens.iter().find(|(name, _)| name == on);
        match self {
            Target::Screen(on) => screen(on).map(|(_, pixels)| pixels.clone()),
            Target::Area(on, area) => screen(on)?.1.cut(*area),
            Target::Window(offered, _) => {
                let window = window?;
                let scale = f64::from(window.size()[0]) / f64::from(offered.size[0].max(1));
                Some(window.rounded(offered.rounding * scale))
            }
        }
    }
}

/// A frozen monitor.
struct Screen {
    name: String,
    monitor: gdk::Monitor,
    pixels: Pixels,
    window: ApplicationWindow,
    stage: Stage,
}

impl Screen {
    /// Where it is in the layout, and its size there.
    fn place(&self) -> ([f64; 2], [f64; 2]) {
        let on = self.monitor.geometry();
        let two = |a: i32, b: i32| [f64::from(a), f64::from(b)];
        (two(on.x(), on.y()), two(on.width(), on.height()))
    }

    /// Its picture's pixels in one of the layout's.
    fn scale(&self) -> [f64; 2] {
        let (size, has) = (self.place().1, self.pixels.size());
        [0, 1].map(|i| f64::from(has[i]) / size[i].max(1.0))
    }

    /// Where `area` of its picture is on the stage.
    fn shown(&self, area: Area) -> Rect {
        let [across, down] = self.scale();
        let to = |v: i32, scale: f64| (f64::from(v) / scale) as f32;
        Rect::new(
            to(area.x, across),
            to(area.y, down),
            to(area.width, across),
            to(area.height, down),
        )
    }

    /// Where `window` is on the stage, if some of it is.
    fn shows(&self, window: &Offered) -> Option<Rect> {
        let ([x, y], [width, height]) = self.place();
        let at = Rect::new(
            (f64::from(window.at[0]) - x) as f32,
            (f64::from(window.at[1]) - y) as f32,
            window.size[0] as f32,
            window.size[1] as f32,
        );
        let all = Rect::new(0.0, 0.0, width as f32, height as f32);
        at.intersection(&all).map(|_| at)
    }
}

/// While the button is down.
#[derive(Debug, Clone, Copy)]
struct Drag {
    /// Where it went down, in the picture's pixels.
    from: [f64; 2],
    /// What it took hold of, of the area there was.
    grip: Option<(Area, Grip)>,
    /// It has gone far enough to be more than a click.
    far: bool,
    /// The area before.
    before: Option<(usize, Area)>,
}

/// While something is chosen.
struct Open {
    screens: Vec<Screen>,
    windows: Vec<Offered>,
    bar: Bar,
    kind: Cell<Kind>,
    /// Letting go of the button takes the area.
    at_once: Cell<bool>,
    timer: Cell<u32>,
    /// The monitor that is chosen, or worked on.
    at: Cell<usize>,
    /// The window chosen, or under the pointer.
    window: Cell<Option<usize>>,
    area: Cell<Option<(usize, Area)>>,
    drag: Cell<Option<Drag>>,
    /// Something was taken, and nothing else is.
    taking: Cell<bool>,
}

impl Open {
    fn show(&self) {
        let kind = self.kind.get();
        let drawing = self.drag.get().is_some_and(|drag| drag.far);
        self.bar.stand_aside(drawing && kind == Kind::Area);
        let window = self
            .window
            .get()
            .and_then(|window| self.windows.get(window));
        for (i, screen) in self.screens.iter().enumerate() {
            let radius = window.map_or(0.0, |window| window.rounding as f32);
            let on_window = window.and_then(|window| screen.shows(window));
            let area = self.area.get().filter(|(on, _)| *on == i);
            let size = |area: Area| Some(area.words());
            screen.stage.view(match kind {
                Kind::Screen if self.at.get() == i => {
                    let all = Area::whole(screen.pixels.size());
                    View {
                        chosen: Some(screen.shown(all)),
                        words: size(all),
                        ..View::default()
                    }
                }
                Kind::Screen => View::default(),
                Kind::Window => View {
                    chosen: on_window,
                    radius,
                    shaded: true,
                    ..View::default()
                },
                Kind::Area => match area {
                    Some((_, area)) => View {
                        chosen: Some(screen.shown(area)),
                        handles: !drawing,
                        words: size(area),
                        ..View::default()
                    },
                    None => View::default(),
                },
            });
        }
    }

    /// What is chosen, in words.
    fn words(&self) -> String {
        match self.kind.get() {
            Kind::Screen => {
                let screen = &self.screens[self.at.get()];
                let [width, height] = screen.pixels.size();
                format!(
                    "The whole screen {}, {width} by {height} pixels",
                    screen.name
                )
            }
            Kind::Window => match self.window.get().and_then(|i| self.windows.get(i)) {
                Some(window) => format!("Window {}", window.name()),
                None => "No window".into(),
            },
            Kind::Area => match self.area.get() {
                Some((_, area)) => format!(
                    "Area, {} by {} pixels, {} from the left, {} from the top",
                    area.width, area.height, area.x, area.y
                ),
                None => "No area yet".into(),
            },
        }
    }

    /// Tells a screen reader, `first` something else.
    fn say(&self, first: &str) {
        let words = format!("{first}{}", self.words());
        for screen in &self.screens {
            skyarch_ui::speak(&screen.stage, &words);
        }
        if let Some(screen) = self.screens.get(self.at.get()) {
            let medium = gtk::AccessibleAnnouncementPriority::Medium;
            screen.stage.announce(&words, medium);
        }
    }

    fn choose(&self, kind: Kind) {
        self.kind.set(kind);
        if kind == Kind::Window && self.window.get().is_none() && !self.windows.is_empty() {
            self.window.set(Some(0));
        }
        self.bar.show(kind, self.timer.get(), self.at_once.get());
        self.show();
        let hint = kind.hint(self.at_once.get());
        self.say(&format!("{hint}. "));
    }

    fn set_timer(&self, seconds: u32) {
        self.timer.set(seconds);
        self.bar.show(self.kind.get(), seconds, self.at_once.get());
    }

    /// Where the pointer is, on the stage of `screen`.
    fn pointer(&self, screen: usize, [x, y]: [f64; 2]) {
        let its = &self.screens[screen];
        let (origin, _) = its.place();
        let window = window_at(&self.windows, [origin[0] + x, origin[1] + y]);
        let mut cursor = "pointer";
        match self.kind.get() {
            Kind::Screen => self.at.set(screen),
            Kind::Window => {
                self.at.set(screen);
                self.window.set(window);
                if window.is_none() {
                    cursor = "default";
                }
            }
            Kind::Area => {
                self.window.set(window);
                cursor = self
                    .grip(screen, [x, y])
                    .map_or("crosshair", |(_, grip)| grip.cursor());
            }
        }
        its.stage.set_cursor_from_name(Some(cursor));
        self.show();
    }

    /// What of the area there is at a place of the stage.
    fn grip(&self, screen: usize, [x, y]: [f64; 2]) -> Option<(Area, Grip)> {
        let (_, area) = self.area.get().filter(|(on, _)| *on == screen)?;
        let [across, down] = self.screens[screen].scale();
        let grip = area.grip([x * across, y * down], REACH * across)?;
        Some((area, grip))
    }

    fn drag_begins(&self, screen: usize, [x, y]: [f64; 2]) {
        let [across, down] = self.screens[screen].scale();
        self.drag.set(Some(Drag {
            from: [x * across, y * down],
            grip: self.grip(screen, [x, y]),
            far: false,
            before: self.area.get(),
        }));
    }

    fn drag_goes(&self, screen: usize, [dx, dy]: [f64; 2]) {
        let Some(mut drag) = self.drag.get() else {
            return;
        };
        drag.far |= dx.hypot(dy) >= SMALLEST;
        self.drag.set(Some(drag));
        if !drag.far || self.kind.get() != Kind::Area {
            return;
        }
        let (scale, size) = (
            self.screens[screen].scale(),
            self.screens[screen].pixels.size(),
        );
        let by = [dx * scale[0], dy * scale[1]];
        let area = match drag.grip {
            Some((area, grip)) => area.dragged(grip, by, size),
            None => {
                let to = [drag.from[0] + by[0], drag.from[1] + by[1]];
                Area::between(drag.from, to, size)
            }
        };
        self.at.set(screen);
        self.area.set(Some((screen, area)));
        self.show();
    }

    /// The button was let go: whether that takes what is chosen.
    fn drag_ends(&self) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        if drag.far && self.kind.get() == Kind::Area {
            // Drawn along one line, it is none.
            if self.area.get().is_some_and(|(_, area)| area.is_empty()) {
                self.area.set(drag.before);
            }
            self.show();
            self.say("");
            return self.at_once.get() && self.area.get().is_some();
        }
        match self.kind.get() {
            Kind::Screen => true,
            Kind::Window => self.window.get().is_some(),
            // An area is only ever drawn: a click takes nothing.
            Kind::Area => false,
        }
    }

    /// The drag was broken off.
    fn drag_breaks(&self) {
        if let Some(drag) = self.drag.take() {
            self.area.set(drag.before);
            self.show();
        }
    }

    /// An arrow key: goes to another screen or window, or moves the area, by a pixel where it is `fine`. With
    /// `resize` its right and lower edges go there.
    fn arrow(&self, way: Way, resize: bool, fine: bool) {
        match self.kind.get() {
            Kind::Screen => {
                let count = self.screens.len();
                let on = self.at.get() + if way.0 + way.1 > 0 { 1 } else { count - 1 };
                self.at.set(on % count);
            }
            Kind::Window => {
                let next = match self.window.get() {
                    Some(window) => next_window(&self.windows, window, way).or(Some(window)),
                    None => (!self.windows.is_empty()).then_some(0),
                };
                self.window.set(next);
            }
            Kind::Area => {
                let Some((on, area)) = self.area.get() else {
                    self.begin_area();
                    return;
                };
                let (scale, size) = (self.screens[on].scale(), self.screens[on].pixels.size());
                let step = |way: i32, scale: f64| {
                    way * if fine {
                        1
                    } else {
                        (STEP * scale).round() as i32
                    }
                };
                let by = (step(way.0, scale[0]), step(way.1, scale[1]));
                let area = match resize {
                    true => area.resized(by, size),
                    false => area.moved(by, size),
                };
                self.area.set(Some((on, area)));
            }
        }
        self.show();
        self.say("");
    }

    /// The keyboard needs one to begin with.
    fn begin_area(&self) {
        let on = self.at.get();
        let area = Area::middle(self.screens[on].pixels.size());
        self.area.set(Some((on, area)));
        self.show();
        self.say("");
    }

    fn target(&self) -> Option<Target> {
        let name = |on: usize| self.screens.get(on).map(|screen| screen.name.clone());
        match self.kind.get() {
            Kind::Screen => name(self.at.get()).map(Target::Screen),
            Kind::Area => {
                let (on, area) = self.area.get()?;
                Some(Target::Area(name(on)?, area))
            }
            Kind::Window => {
                let window = self.windows.get(self.window.get()?)?;
                let on = self.screens.iter().position(|s| s.shows(window).is_some());
                Some(Target::Window(window.clone(), name(on?)?))
            }
        }
    }
}

type Veiled = Box<dyn Fn(bool)>;

pub struct Screenshots {
    app: Application,
    settings: Option<gio::Settings>,
    open: RefCell<Option<Rc<Open>>>,
    preview: Rc<Preview>,
    /// The screen is being frozen.
    freezing: Cell<bool>,
    /// The timer that runs, and which it is.
    timer: RefCell<Option<ApplicationWindow>>,
    turn: Cell<u32>,
    veiled: RefCell<Option<Veiled>>,
}

impl Screenshots {
    pub fn new(
        app: &Application,
        tasks: &Rc<Tasks>,
        settings: Option<gio::Settings>,
    ) -> Rc<Screenshots> {
        Rc::new(Screenshots {
            app: app.clone(),
            settings,
            open: RefCell::default(),
            preview: Preview::new(app, tasks),
            freezing: Cell::default(),
            timer: RefCell::default(),
            turn: Cell::default(),
            veiled: RefCell::default(),
        })
    }

    /// Calls `veiled` as the frozen screen comes up, once it was taken, and as it goes.
    pub fn connect_veiled(&self, veiled: impl Fn(bool) + 'static) {
        *self.veiled.borrow_mut() = Some(Box::new(veiled));
    }

    /// Calls `gone` each time the preview goes off the screen.
    pub fn connect_gone(&self, gone: impl Fn() + 'static) {
        self.preview.connect_gone(gone);
    }

    /// From the Apps menu, which is still on its way off the screen.
    pub fn from_menu(self: &Rc<Self>) {
        let this = self.clone();
        glib::timeout_add_local_once(MENU_GONE, move || this.begin(Ask::Menu));
    }

    pub fn begin(self: &Rc<Self>, ask: Ask) {
        let open = self.open.borrow().clone();
        if let Some(open) = open {
            if open.taking.get() {
                return;
            }
            // The keys go on working on the frozen screen.
            open.at_once.set(ask == Ask::Area);
            match ask {
                Ask::Screen => {
                    open.choose(Kind::Screen);
                    self.take(false);
                }
                Ask::Area => open.choose(Kind::Area),
                Ask::Menu => open.choose(open.kind.get()),
            }
            return;
        }
        // The password's window has the keyboard, and so has the veil that another program's picture is drawn on.
        let taken = ask != Ask::Screen && (password::is_up() || picture::is_veiled());
        if taken || self.freezing.replace(true) {
            return;
        }
        self.stop_timer();
        self.preview.hide();
        let which = match ask {
            Ask::Screen => Which::InUse,
            _ => Which::All,
        };
        let this = self.clone();
        glib::spawn_future_local(async move {
            let with_windows = ask != Ask::Screen;
            let frozen = in_thread(move || client::freeze(&which, with_windows)).await;
            this.freezing.set(false);
            match frozen {
                Err(why) => this.preview.refuse(&why),
                Ok(frozen) if ask == Ask::Screen => {
                    let target = Target::Screen(frozen.focused.clone());
                    this.finish(target, frozen.screens, None).await;
                }
                Ok(frozen) => this.show(frozen, ask),
            }
        });
    }

    /// Puts the frozen screens up, to choose on.
    fn show(self: &Rc<Self>, frozen: Frozen, ask: Ask) {
        if password::is_up() || picture::is_veiled() {
            thread::spawn(client::close);
            return;
        }
        let mut screens = Vec::new();
        for (name, pixels) in frozen.screens {
            let Some(monitor) = monitor(&name) else {
                continue;
            };
            let stage = Stage::new(pixels.texture());
            let window = self.layer(&stage, &monitor);
            screens.push(Screen {
                name,
                monitor,
                pixels,
                window,
                stage,
            });
        }
        if screens.is_empty() {
            thread::spawn(client::close);
            return;
        }
        let at = screens.iter().position(|s| s.name == frozen.focused);
        let at = at.unwrap_or(0);
        let weak = Rc::downgrade(self);
        let bar = Bar::new(move |press| {
            if let Some(this) = weak.upgrade() {
                this.pressed(press);
            }
        });
        let over = gtk::Overlay::new();
        let stage = screens[at].stage.clone();
        screens[at].window.set_child(gtk::Widget::NONE);
        over.set_child(Some(&stage));
        over.add_overlay(bar.root());
        screens[at].window.set_child(Some(&over));

        let kept = self.settings.as_ref().map(|s| s.string(KIND));
        let kind = match ask {
            Ask::Menu => kept.and_then(|kind| Kind::parse(&kind)),
            _ => None,
        };
        let open = Rc::new(Open {
            screens,
            windows: frozen.windows,
            bar,
            kind: Cell::new(Kind::Area),
            at_once: Cell::new(ask == Ask::Area),
            timer: Cell::new(0),
            at: Cell::new(at),
            window: Cell::default(),
            area: Cell::default(),
            drag: Cell::default(),
            taking: Cell::default(),
        });
        for i in 0..open.screens.len() {
            self.listen(&open, i);
        }
        *self.open.borrow_mut() = Some(open.clone());
        if ask == Ask::Menu {
            open.area
                .set(Some((at, Area::middle(open.screens[at].pixels.size()))));
        }
        open.choose(kind.unwrap_or(Kind::Area));
        for screen in &open.screens {
            screen.window.present();
        }
        stage.grab_focus();
        self.tell_veiled(true);
    }

    fn layer(&self, stage: &Stage, monitor: &gdk::Monitor) -> ApplicationWindow {
        let window = ApplicationWindow::new(&self.app);
        window.add_css_class("screenshot");
        window.set_title(Some("skyarch: take a screenshot"));
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some(SCREENSHOT));
        window.set_monitor(Some(monitor));
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_exclusive_zone(-1);
        // It takes every click, so Escape always leaves it.
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        window.set_child(Some(stage));
        window
    }

    fn listen(self: &Rc<Self>, open: &Rc<Open>, i: usize) {
        let screen = &open.screens[i];
        let on = |does: fn(&Rc<Screenshots>, &Rc<Open>, usize, [f64; 2])| {
            let (this, open) = (Rc::downgrade(self), Rc::downgrade(open));
            move |x: f64, y: f64| {
                if let Some((this, open)) = this.upgrade().zip(open.upgrade())
                    && !open.taking.get()
                {
                    does(&this, &open, i, [x, y]);
                }
            }
        };
        let pointer = gtk::EventControllerMotion::new();
        let moves = on(|_, open, i, at| open.pointer(i, at));
        pointer.connect_motion(move |_, x, y| moves(x, y));
        screen.stage.add_controller(pointer);

        let drag = gtk::GestureDrag::new();
        let begins = on(|_, open, i, at| {
            open.pointer(i, at);
            open.drag_begins(i, at);
        });
        drag.connect_drag_begin(move |_, x, y| begins(x, y));
        let goes = on(|_, open, i, by| open.drag_goes(i, by));
        drag.connect_drag_update(move |_, x, y| goes(x, y));
        // One that is broken off ends too, right after.
        let breaks = on(|_, open, _, _| open.drag_breaks());
        drag.connect_cancel(move |_, _| breaks(0.0, 0.0));
        let ends = on(|this, open, i, by| {
            open.drag_goes(i, by);
            if open.drag_ends() {
                this.take(true);
            }
        });
        drag.connect_drag_end(move |_, x, y| ends(x, y));
        screen.stage.add_controller(drag);

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (this, open) = (Rc::downgrade(self), Rc::downgrade(open));
        keys.connect_key_pressed(move |_, key, code, held| {
            match this.upgrade().zip(open.upgrade()) {
                Some((this, open)) => this.key(&open, key, code, held),
                None => glib::Propagation::Proceed,
            }
        });
        screen.window.add_controller(keys);
    }

    fn key(
        self: &Rc<Self>,
        open: &Rc<Open>,
        key: gdk::Key,
        code: u32,
        held: gdk::ModifierType,
    ) -> glib::Propagation {
        use gdk::Key;
        if key == Key::Escape {
            self.close();
            return glib::Propagation::Stop;
        }
        if open.taking.get() {
            return glib::Propagation::Stop;
        }
        let in_bar = open.bar.has_focus();
        let way = match key {
            Key::Left | Key::KP_Left => Some((-1, 0)),
            Key::Right | Key::KP_Right => Some((1, 0)),
            Key::Up | Key::KP_Up => Some((0, -1)),
            Key::Down | Key::KP_Down => Some((0, 1)),
            _ => None,
        };
        if let Some(way) = way {
            // From one button to the next.
            if in_bar {
                return glib::Propagation::Proceed;
            }
            let has = |modifier| held.contains(modifier);
            let (resize, fine) = (
                has(gdk::ModifierType::SHIFT_MASK),
                has(gdk::ModifierType::CONTROL_MASK),
            );
            open.arrow(way, resize, fine);
            return glib::Propagation::Stop;
        }
        match key {
            // On one of the bar's buttons these press it.
            Key::Return | Key::KP_Enter | Key::ISO_Enter if !in_bar => self.take(false),
            Key::space if !in_bar => self.choose(
                open,
                match open.kind.get() {
                    Kind::Window => Kind::Area,
                    Kind::Area | Kind::Screen => Kind::Window,
                },
            ),
            Key::t | Key::T => {
                let now = TIMERS.iter().position(|s| *s == open.timer.get());
                open.set_timer(TIMERS[(now.unwrap_or(0) + 1) % TIMERS.len()]);
            }
            // The digits' keys, whatever the layout has on them.
            _ => match code.checked_sub(10).and_then(|n| Kind::ALL.get(n as usize)) {
                Some(kind) => self.choose(open, *kind),
                None => return glib::Propagation::Proceed,
            },
        }
        glib::Propagation::Stop
    }

    fn pressed(self: &Rc<Self>, press: Press) {
        let Some(open) = self.open.borrow().clone() else {
            return;
        };
        match press {
            Press::Leave => self.close(),
            _ if open.taking.get() => {}
            Press::Kind(kind) => self.choose(&open, kind),
            Press::Timer(seconds) => open.set_timer(seconds),
            Press::Take => self.take(true),
        }
    }

    /// The user chose this kind, which the bar begins with the next time.
    fn choose(&self, open: &Open, kind: Kind) {
        open.choose(kind);
        if let Some(settings) = &self.settings
            && let Err(e) = settings.set_string(KIND, kind.id())
        {
            eprintln!("skyarch-shell: the kind of screenshot isn't kept: {e}");
        }
    }

    /// Takes what is chosen, now or when the timer has run out.
    fn take(self: &Rc<Self>, clicked: bool) {
        let Some(open) = self.open.borrow().clone() else {
            return;
        };
        let Some(target) = open.target() else {
            if open.kind.get() == Kind::Area {
                open.begin_area();
            }
            return;
        };
        if open.taking.replace(true) {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            let timer = open.timer.get();
            let window = match &target {
                Target::Window(window, _) if timer == 0 => window.address.clone(),
                _ => String::new(),
            };
            let taken = in_thread(move || client::take(&window, clicked)).await;
            // They left meanwhile.
            let still = this
                .open
                .borrow()
                .as_ref()
                .is_some_and(|now| Rc::ptr_eq(now, &open));
            if !still {
                return;
            }
            let window = match taken {
                Ok(window) => window,
                Err(why) => {
                    open.taking.set(false);
                    open.show();
                    open.bar.refuse(&why);
                    open.say(&format!("{why}. "));
                    return;
                }
            };
            let screens = open.screens.iter();
            let screens = screens
                .map(|s| (s.name.clone(), s.pixels.clone()))
                .collect();
            this.close();
            match timer {
                0 => this.finish(target, screens, window).await,
                seconds => this.wait(target, seconds).await,
            }
        });
    }

    /// Counts down, and takes it as it is then.
    async fn wait(self: &Rc<Self>, target: Target, seconds: u32) {
        let turn = self.turn.get();
        let window = self.timer_window(&target);
        let row = gtk::Box::new(Orientation::Horizontal, 12);
        row.add_css_class("screenshot-card");
        let words = gtk::Label::new(None);
        words.set_width_chars(16);
        row.append(&words);
        let cancel = button("Cancel", Variant::Outline);
        let weak = Rc::downgrade(self);
        cancel.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.stop_timer();
            }
        });
        row.append(&cancel);
        window.set_child(Some(&row));
        self.timer.replace(Some(window.clone()));
        for left in (1..=seconds).rev() {
            let said = format!("Screenshot in {left} s");
            words.set_text(&said);
            window.present();
            if left == seconds || left <= 3 {
                window.announce(&said, gtk::AccessibleAnnouncementPriority::Medium);
            }
            glib::timeout_future_seconds(1).await;
            if self.turn.get() != turn {
                return;
            }
        }
        self.stop_timer();
        // It may have been called for otherwise in this very moment.
        if self.freezing.replace(true) {
            return;
        }
        let which = Which::Named(target.monitor().to_owned());
        let address = match &target {
            Target::Window(window, _) => Some(window.address.clone()),
            _ => None,
        };
        let taken = in_thread(move || {
            let frozen = client::freeze(&which, address.is_some())?;
            let window = match address {
                Some(address) => client::take(&address, false)?,
                None => None,
            };
            Ok((frozen, window))
        });
        let taken = taken.await;
        self.freezing.set(false);
        match taken {
            Ok((frozen, window)) => self.finish(target, frozen.screens, window).await,
            Err(why) => self.preview.refuse(&why),
        }
    }

    fn timer_window(&self, target: &Target) -> ApplicationWindow {
        let window = ApplicationWindow::new(&self.app);
        window.add_css_class("screenshot");
        window.set_title(Some("skyarch: screenshot timer"));
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some(&format!("{SCREENSHOT}-timer")));
        window.set_monitor(monitor(target.monitor()).as_ref());
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_anchor(Edge::Bottom, true);
        window.set_margin(Edge::Bottom, 48);
        window.set_default_size(1, 1);
        window
    }

    fn stop_timer(&self) {
        self.turn.set(self.turn.get().wrapping_add(1));
        if let Some(window) = self.timer.take() {
            window.destroy();
        }
    }

    /// Copies and saves it, and shows it.
    async fn finish(
        self: &Rc<Self>,
        target: Target,
        screens: Vec<(String, Pixels)>,
        window: Option<Pixels>,
    ) {
        let on = monitor(target.monitor());
        let cut = in_thread(move || {
            // The windows that weren't taken are in memory until then.
            client::close();
            target
                .cut(&screens, window)
                .ok_or_else(|| "that isn't on the screen any more".to_owned())
        });
        let pixels = match cut.await {
            Ok(pixels) => pixels,
            Err(why) => return self.preview.refuse(&why),
        };
        self.preview.show(&pixels.texture(), on);
        let made = in_thread(move || {
            let png = pixels.png().map_err(|e| e.to_string())?;
            let saved = taken::save(&taken::folder(), &taken::name(), &png);
            Ok((glib::Bytes::from_owned(png), saved.map_err(|e| why(&e))))
        });
        let (png, saved) = match made.await {
            Ok(made) => made,
            Err(why) => return self.preview.refuse(&why),
        };
        // The shell has it from here on, for whoever pastes.
        let picture = gdk::ContentProvider::for_bytes("image/png", &png);
        let copied = gdk::Display::default().map(|d| d.clipboard().set_content(Some(&picture)));
        let copied = matches!(copied, Some(Ok(())));
        if !copied {
            eprintln!("skyarch-shell: the clipboard didn't take the screenshot");
        }
        if let Err(why) = &saved {
            eprintln!("skyarch-shell: the screenshot isn't saved: {why}");
        }
        self.preview.done(&png, copied, saved);
    }

    /// Leaves without a screenshot.
    pub fn close(&self) {
        let Some(open) = self.open.take() else {
            return;
        };
        for screen in &open.screens {
            screen.window.destroy();
        }
        // Not where one is just taken: what is left goes then.
        if !open.taking.get() {
            thread::spawn(client::close);
        }
        self.tell_veiled(false);
    }

    /// The screen is locked, or something needs it that mustn't be covered: nothing of this stays.
    pub fn leave(&self) {
        self.close();
        self.stop_timer();
        self.preview.hide();
    }

    /// Something needs the screen while `held`.
    pub fn make_room(&self, held: bool) {
        if held {
            self.close();
        }
    }

    /// Goes where it lies over the approval, and says whether it did.
    pub fn uncover(&self, look: Option<&Look>) -> bool {
        // The frozen screen is over all of it.
        let covers = self.open.borrow().is_some();
        self.close();
        self.preview.uncover(look) || covers
    }

    /// A card came or went.
    pub fn room_changed(&self) {
        self.preview.room_changed();
    }

    fn tell_veiled(&self, up: bool) {
        if let Some(veiled) = self.veiled.borrow().as_ref() {
            veiled(up);
        }
    }
}

/// Does what waits or takes long beside the main loop.
async fn in_thread<T: Send + 'static>(
    does: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let done = gio::spawn_blocking(does).await;
    done.unwrap_or_else(|_| Err("something went wrong".into()))
}

/// The monitor of that name.
fn monitor(name: &str) -> Option<gdk::Monitor> {
    let monitors = gdk::Display::default()?.monitors();
    let mut monitors = monitors.iter::<gdk::Monitor>().flatten();
    monitors.find(|monitor| monitor.connector().as_deref() == Some(name))
}

/// Why it couldn't be saved, in plain words.
fn why(error: &std::io::Error) -> String {
    use std::io::ErrorKind as Is;
    match error.kind() {
        Is::StorageFull | Is::QuotaExceeded => "the disk is full".into(),
        Is::PermissionDenied | Is::ReadOnlyFilesystem | Is::AlreadyExists | Is::NotADirectory => {
            "Pictures/Screenshots can't be written to".into()
        }
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_hyprlands_own_word_for_a_key_asks_for_one() {
        let event = |name: &str, data: &str| Event::Other {
            name: name.into(),
            data: data.into(),
        };
        let ask = |data| Ask::of(&event("custom", data));
        assert_eq!(ask("skyarch-screenshot screen"), Some(Ask::Screen));
        assert_eq!(ask("skyarch-screenshot area"), Some(Ask::Area));
        assert_eq!(ask("skyarch-screenshot menu"), Some(Ask::Menu));
        assert_eq!(ask("skyarch-screenshot"), None);
        assert_eq!(ask("skyarch-elsewhere focus"), None);
        // A window's title can't.
        let title = event("windowtitlev2", "skyarch-screenshot screen");
        assert_eq!(Ask::of(&title), None);
    }

    #[test]
    fn what_was_chosen_is_cut_out_of_its_own_screen() {
        let of = |colour: u8, width: u32| {
            let bytes = vec![colour; width as usize * 4 * 30];
            Pixels::new([width, 30], width * 4, true, false, bytes).unwrap()
        };
        let screens = [
            ("eDP-1".to_owned(), of(1, 60)),
            ("DP-1".to_owned(), of(2, 40)),
        ];
        let area = Area {
            x: 30,
            y: 10,
            width: 20,
            height: 5,
        };
        let size = |target: &Target, window| target.cut(&screens, window).map(|p| p.size());
        let whole = Target::Screen("DP-1".into());
        assert_eq!(size(&whole, None), Some([40, 30]));
        let part = |on: &str| Target::Area(on.into(), area);
        assert_eq!(size(&part("eDP-1"), None), Some([20, 5]));
        assert_eq!(size(&part("DP-1"), None), Some([10, 5]));
        assert_eq!(size(&part("DP-2"), None), None, "it has gone");
        let window = Offered {
            address: "0x1".into(),
            at: [0, 0],
            size: [20, 15],
            class: "kitty".into(),
            title: "htop".into(),
            rounding: 4.0,
        };
        let alone = Target::Window(window, "eDP-1".into());
        assert_eq!(size(&alone, Some(of(3, 40))), Some([40, 30]));
        assert_eq!(size(&alone, None), None);
    }

    #[test]
    fn why_a_file_isnt_there_is_said_plainly() {
        let full = std::io::Error::from(std::io::ErrorKind::StorageFull);
        assert_eq!(why(&full), "the disk is full");
    }
}
