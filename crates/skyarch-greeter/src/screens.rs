//! The sky on every screen, and the words for `skyarch-login`, which watches over what is on it.

use std::cell::{Cell, RefCell};
use std::io::Write as _;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk::prelude::*;
use gtk::{ApplicationWindow, gdk, gio, glib};
use gtk4_layer_shell::{Edge, Layer, LayerShell};
use skyarch_sky::Place;

/// How often it says that it lives.
const BEAT: Duration = Duration::from_secs(2);
/// How often the stars move on, as on the wallpaper.
const REDRAW: Duration = Duration::from_secs(60);

/// A word for `skyarch-login`. Once that is gone, so is what this window is for.
pub fn tell(word: &str) {
    let mut out = std::io::stdout();
    if writeln!(out, "{word}").and_then(|()| out.flush()).is_err() {
        std::process::exit(1);
    }
}

/// F1 in `window` asks for the text login.
pub fn text_with_f1(window: &ApplicationWindow) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(|_, key, _, _| {
        if key == gdk::Key::F1 {
            tell("text");
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
}

/// A crash leaves no picture of the memory, where a password may be, and no other program of this account can look
/// into it.
pub fn hide_memory(program: &str) {
    let hidden =
        rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable);
    if let Err(e) = hidden {
        eprintln!("{program}: its memory could be read: {e}");
    }
}

/// What the skies are there for.
pub trait Front: 'static {
    /// Of the windows with the sky.
    const TITLE: &'static str;
    const LAYER: Layer;

    fn is_dark(&self) -> bool;
    /// How many lines of the sun's reflection there is room for on this screen.
    fn lines(&self, over: &gtk::Overlay, height: i32) -> usize;
    /// A window with the sky was made.
    fn dress(&self, window: &ApplicationWindow);
    /// `heard` is to be told when the picture has to be drawn anew.
    fn connect_look(&self, heard: Box<dyn Fn()>);
    /// There are other screens than before, and this is the first.
    fn arrive(self: &Rc<Self>, _window: &ApplicationWindow, _over: &gtk::Overlay) {}
    /// This screen is gone.
    fn leave(&self, _over: &gtk::Overlay) {}
    /// The first picture is there: now what can wait.
    fn settled(self: &Rc<Self>) {}
}

/// Tells `skyarch-login` that this program came up, and that it lives.
#[derive(Debug, Default)]
pub struct Signs {
    shown: Cell<bool>,
}

impl Signs {
    pub fn start(display: &gdk::Display) -> Rc<Signs> {
        let signs = Rc::<Signs>::default();
        glib::timeout_add_local(BEAT, {
            let (display, signs) = (display.clone(), signs.clone());
            move || {
                // Waits for Hyprland's answer: where that hangs, no word comes.
                display.sync();
                if signs.shown.get() {
                    tell("alive");
                }
                glib::ControlFlow::Continue
            }
        });
        signs
    }

    /// Says so once `window` was on a screen, if none was before, and does `then`.
    pub fn watch(self: &Rc<Self>, window: &ApplicationWindow, then: impl Fn() + 'static) {
        if self.shown.get() {
            return;
        }
        let signs = self.clone();
        let frames = Cell::new(0);
        // The second frame comes only after Hyprland showed the first.
        window.add_tick_callback(move |window, _| {
            window.queue_draw();
            frames.set(frames.get() + 1);
            if frames.get() < 3 {
                return glib::ControlFlow::Continue;
            }
            if !signs.shown.replace(true) {
                tell("shown");
                then();
            }
            glib::ControlFlow::Break
        });
    }
}

/// A window on each screen, with the sky.
pub struct Screens<F> {
    app: gtk::Application,
    front: Rc<F>,
    signs: Option<Rc<Signs>>,
    place: Place,
    windows: RefCell<Vec<Screen>>,
}

struct Screen {
    window: ApplicationWindow,
    over: gtk::Overlay,
    sky: gtk::DrawingArea,
}

impl<F: Front> Screens<F> {
    /// Shows them for as long as the program runs. `signs` are given by the first, unless another window does that.
    pub fn start(
        app: &gtk::Application,
        display: &gdk::Display,
        front: &Rc<F>,
        signs: Option<Rc<Signs>>,
    ) {
        let screens = Rc::new(Screens {
            app: app.clone(),
            front: front.clone(),
            signs,
            place: skyarch_wallpaper::find_place(""),
            windows: RefCell::default(),
        });
        // Without a screen for a moment it lives on.
        std::mem::forget(app.hold());
        let monitors = display.monitors();
        screens.place(&monitors);
        monitors.connect_items_changed({
            let screens = screens.clone();
            move |monitors, _, _, _| screens.place(monitors)
        });
        screens.front.connect_look(Box::new({
            let screens = Rc::downgrade(&screens);
            move || {
                for screen in screens.upgrade().iter().flat_map(|s| s.skies()) {
                    screen.queue_draw();
                }
            }
        }));
        glib::timeout_add_local(REDRAW, {
            let screens = screens.clone();
            move || {
                screens
                    .skies()
                    .iter()
                    .for_each(gtk::prelude::WidgetExt::queue_draw);
                glib::ControlFlow::Continue
            }
        });
    }

    fn skies(&self) -> Vec<gtk::DrawingArea> {
        self.windows
            .borrow()
            .iter()
            .map(|screen| screen.sky.clone())
            .collect()
    }

    /// Windows for new screens, and none for those that are gone.
    fn place(self: &Rc<Self>, monitors: &gio::ListModel) {
        let there: Vec<gdk::Monitor> = monitors.iter::<gdk::Monitor>().flatten().collect();
        let mut windows = self.windows.borrow_mut();
        windows.retain(|screen| {
            let stays = screen
                .window
                .monitor()
                .is_some_and(|monitor| there.contains(&monitor));
            if !stays {
                self.front.leave(&screen.over);
                screen.window.close();
            }
            stays
        });
        for monitor in &there {
            if !windows
                .iter()
                .any(|screen| screen.window.monitor().as_ref() == Some(monitor))
            {
                windows.push(self.make(monitor));
            }
        }
        if let Some(screen) = windows.first() {
            self.front.arrive(&screen.window, &screen.over);
        }
        for screen in windows.iter() {
            screen.window.present();
            // The sun's reflection makes room for the form.
            screen.sky.queue_draw();
        }
    }

    fn make(self: &Rc<Self>, monitor: &gdk::Monitor) -> Screen {
        let window = ApplicationWindow::new(&self.app);
        window.add_css_class("login");
        window.set_title(Some(F::TITLE));
        window.init_layer_shell();
        window.set_layer(F::LAYER);
        window.set_namespace(Some("skyarch-greeter"));
        window.set_monitor(Some(monitor));
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_exclusive_zone(-1);
        self.front.dress(&window);

        // A picture, nothing to read: out of what AT-SPI shows.
        let sky: gtk::DrawingArea = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .build();
        let over = gtk::Overlay::new();
        over.set_child(Some(&sky));
        let (weak, on) = (Rc::downgrade(self), over.downgrade());
        sky.set_draw_func(move |_, cr, width, height| {
            let (Some(screens), Some(over)) = (weak.upgrade(), on.upgrade()) else {
                return;
            };
            let size = (f64::from(width), f64::from(height));
            let palette = if screens.front.is_dark() {
                &skyarch_wallpaper::DARK
            } else {
                &skyarch_wallpaper::LIGHT
            };
            let now = skyarch_sky::julian_day(SystemTime::now());
            let lines = screens.front.lines(&over, height);
            skyarch_wallpaper::draw(cr, size, palette, &screens.place, now, lines);
        });
        window.set_child(Some(&over));
        if let Some(signs) = &self.signs {
            let front = self.front.clone();
            signs.watch(&window, move || front.settled());
        }
        Screen { window, over, sky }
    }
}
