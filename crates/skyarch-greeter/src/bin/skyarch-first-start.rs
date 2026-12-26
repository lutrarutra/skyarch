//! `skyarch-first-start`: the window of a computer that came with skyarch on its disk, at its first start. It asks for a
//! language, a keyboard, a network, a time zone, a name and a password, and has the account made by
//! `skyarch-first-startd` (docs/first-start.md). Then it logs in with what was just typed.
//!
//! `skyarch-login` starts and watches it as it does the login screen, and hears one word more: `login`, for the login
//! screen, where the account is made but the desktop didn't start.
//!
//! It is a window like others, not a layer: the networks ask for a password in a dialog, which has to come over it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{ApplicationWindow, gdk, gio, glib};
use gtk4_layer_shell::Layer;
use skyarch_greeter::corner::{Corner, Heard};
use skyarch_greeter::greetd::{Ask, Greetd, Told};
use skyarch_greeter::people::{self, Look};
use skyarch_greeter::screens::{Front, Screens, Signs, hide_memory, tell, text_with_f1};
use skyarch_greeter::secret::Secret;
use skyarch_greeter::sessions;
use skyarch_pages::later::later;
use skyarch_pages::{Frame, Lists, Questions, page};
use skyarch_settings::network::NetworkList;
use skyarch_setup::first_start::{self, Way};
use skyarch_setup::install::InstallPage;
use skyarch_ui::{self as ui, Tone};

/// As large as the panel gets, and how far it stays from the screen's edges.
const PANEL: (i32, i32) = (720, 700);
const EDGE: i32 = 24;
/// The corner's height with the room around it, which the panel leaves free where it can.
const CORNER: i32 = 72;

const STYLE: &str = "
/* Nothing is blurred here, so nothing shines through. */
window {
  --glass-strong: #FFFFFF;
}

@media (prefers-color-scheme: dark) {
  window {
    --glass-strong: #18181B;
  }
}

window.first {
  font-family: Inter, sans-serif;
  background: none;
}

.first .panel {
  font-size: 10.5pt;
  color: var(--ink);
  background: var(--glass-strong);
  border: 1px solid var(--border);
  border-radius: 14px;
  box-shadow: 0 18px 50px rgba(0, 0, 0, 0.35);
}

window.first.contrast .panel {
  background: var(--on-glass);
  border-color: var(--ink);
}
";

/// Where everything is. The flags are for tests and pictures, but for `--state`.
#[derive(Debug)]
struct Paths {
    state: Option<PathBuf>,
    socket: PathBuf,
    last: PathBuf,
    look: Look,
}

impl Paths {
    fn from(mut arguments: impl Iterator<Item = String>) -> Result<Paths, String> {
        let mut paths = Paths {
            state: None,
            socket: first_start::SOCKET.into(),
            last: people::LAST.into(),
            look: Look::default(),
        };
        while let Some(flag) = arguments.next() {
            let value = arguments.next().ok_or(format!("{flag} needs a value"))?;
            match flag.as_str() {
                "--state" => paths.state = Some(value.into()),
                "--socket" => paths.socket = value.into(),
                "--last" => paths.last = value.into(),
                "--look" => paths.look.dark = value != "light",
                _ => return Err(format!("{flag}: no such flag")),
            }
        }
        Ok(paths)
    }
}

struct First {
    paths: Paths,
    frame: Rc<Frame>,
    questions: Rc<Questions>,
    /// Kept for as long as it shows: it follows the system.
    networks: Rc<NetworkList>,
    online: Cell<bool>,
    corner: Rc<Corner>,
    greetd: Greetd,
    way: RefCell<Way>,
    drawn: Cell<Option<InstallPage>>,
    /// The account is being made, or logged in to.
    busy: Cell<bool>,
    redraw: RefCell<Option<Box<dyn Fn()>>>,
}

impl First {
    fn new(app: &gtk::Application, paths: Paths, theme: ui::Theme) -> Rc<First> {
        let window = ApplicationWindow::new(app);
        window.set_title(Some("Set up this computer"));
        // The corner looks as on the login screen.
        window.add_css_class("login");
        window.add_css_class("first");
        window.set_decorated(false);
        window.connect_close_request(|_| glib::Propagation::Stop);
        text_with_f1(&window);

        let frame = Frame::within(&window);
        let questions = Questions::new(frame.toasts(), false);
        let networks = NetworkList::new(frame.toasts());
        networks.hide_browser();
        let network = page("Network", "You can also do this later.");
        network.append(networks.root());
        frame.add(InstallPage::Locale, &questions.locale);
        frame.add(InstallPage::Network, &network);
        frame.add(InstallPage::Timezone, &questions.timezone);
        frame.add(InstallPage::User, &questions.you);

        let corner = Corner::new(paths.state.as_deref(), theme);
        corner.set_power_menu(|menu| {
            let icon = gtk::Image::from_icon_name("lucide-terminal-symbolic");
            menu.item(Some(icon), "Set up as text (F1)", || tell("text"));
        });
        corner.dress(&window);
        corner.set_look(paths.look);

        let (heard, told) = async_channel::unbounded();
        let greetd = Greetd::start(std::env::var_os("GREETD_SOCK").map(Into::into), heard);
        let first = Rc::new(First {
            paths,
            frame,
            questions,
            networks,
            online: Cell::default(),
            corner,
            greetd,
            way: RefCell::default(),
            drawn: Cell::default(),
            busy: Cell::default(),
            redraw: RefCell::default(),
        });
        first.lay_out(&window);
        first.connect();
        first.listen(told);
        first.show();
        first
    }

    /// The panel in the middle of the screen, over the sky, and the corner as on the login screen.
    fn lay_out(self: &Rc<Self>, window: &ApplicationWindow) {
        let over = gtk::Overlay::new();
        over.set_child(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
        let panel = self.frame.root();
        panel.add_css_class("panel");
        panel.set_overflow(gtk::Overflow::Hidden);
        over.add_overlay(panel);
        over.add_overlay(self.corner.root());
        let weak = Rc::downgrade(self);
        over.connect_get_child_position(move |over, part| {
            let first = weak.upgrade()?;
            let (width, height) = (over.width(), over.height());
            let (_, natural) = part.preferred_size();
            if part == first.corner.root() {
                let (wide, high) = (natural.width().min(width), natural.height());
                let (x, y) = (width - wide - 24, height - high - 22);
                return Some(gdk::Rectangle::new(x.max(0), y.max(0), wide, high));
            }
            let wide = PANEL.0.min(width - 2 * EDGE).max(1);
            // In the middle, unless it would cover the corner then.
            let high = PANEL.1.min(height - EDGE - CORNER).max(1);
            let y = ((height - high) / 2).min(height - CORNER - high);
            Some(gdk::Rectangle::new((width - wide) / 2, y, wide, high))
        });
        window.set_child(Some(&over));
    }

    fn connect(self: &Rc<Self>) {
        // Calls a method while the window is there.
        fn on<A: 'static>(
            first: &Rc<First>,
            act: impl Fn(&Rc<First>, A) + 'static,
        ) -> impl Fn(A) + 'static {
            let first = Rc::downgrade(first);
            move |heard| {
                if let Some(first) = first.upgrade() {
                    act(&first, heard);
                }
            }
        }
        let back = on(self, |this, ()| {
            this.way.borrow_mut().back();
            this.show();
        });
        self.frame.connect_back(move || back(()));
        let next = on(self, |this, ()| this.next());
        self.frame.connect_next(move || next(()));
        let skip = on(self, |this, ()| this.next());
        self.frame.connect_skip(move || skip(()));
        let online = on(self, |this, online| {
            let joined = !this.online.replace(online) && online;
            this.show();
            // What the page was for is done: Enter goes on.
            if joined && this.drawn.get() == Some(InstallPage::Network) {
                this.frame.focus_next();
            }
        });
        self.networks.connect_changed(online);
        let answered = on(self, |this, ()| this.show());
        self.questions.connect_changed(move || answered(()));
        self.corner.connect(on(self, |this, heard| match heard {
            Heard::Look => {
                if let Some(redraw) = &*this.redraw.borrow() {
                    redraw();
                }
            }
            Heard::Failed(words) => this.frame.toasts().show(&words, Tone::Bad),
            Heard::Closed | Heard::Keys => {}
        }));
        let lists = on(self, |this, lists: Result<Lists, String>| {
            if let Ok(lists) = lists {
                this.questions.show_lists(lists);
            }
        });
        later(|| Ok(Lists::read()), lists);
    }

    /// Shows where the person is, and what can be done there.
    fn show(&self) {
        let page = {
            let way = self.way.borrow();
            self.frame.show(way.flow(), |page| way.is_done(page));
            way.page()
        };
        if self.drawn.replace(Some(page)) == Some(InstallPage::Locale)
            && page != InstallPage::Locale
        {
            self.questions.left_locale();
        }
        let online = self.online.get();
        let filled = self.questions.answers.borrow().problem(page).is_none();
        let ready = match page {
            InstallPage::Network => online,
            InstallPage::User => filled && self.questions.passwords.are_ready(),
            _ => filled,
        };
        let skips = page == InstallPage::Network && !online;
        self.frame.set_skip(skips.then_some("Skip"));
        let words = match page {
            InstallPage::User if self.busy.get() => "Setting up…",
            InstallPage::User => "Create account",
            _ => "Next",
        };
        self.frame.set_next(words, ready);
    }

    fn next(self: &Rc<Self>) {
        if self.busy.get() {
            return;
        }
        let goes_on = self.way.borrow_mut().next(self.online.get());
        if goes_on {
            self.show();
        } else {
            self.make();
        }
    }

    fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        self.frame.set_busy(busy);
        self.show();
    }

    fn make(self: &Rc<Self>) {
        self.questions.passwords.hide();
        self.frame.fail(None);
        self.set_busy(true);
        let answers = self.questions.answers.borrow().clone();
        let secret = Secret::copy(self.questions.passwords.login());
        let socket = self.paths.socket.clone();
        let this = Rc::downgrade(self);
        later(
            move || Ok(first_start::make(&socket, &answers, secret.as_str())),
            move |made| {
                let Some(this) = this.upgrade() else { return };
                match made {
                    Ok(Ok(())) => this.log_in(),
                    Ok(Err(refused)) => {
                        // The service ends when there is an account: its answer was lost.
                        if refused.page.is_none() && !this.paths.socket.exists() {
                            tell("login");
                            return;
                        }
                        this.set_busy(false);
                        if let Some(page) = refused.page {
                            this.way.borrow_mut().go(page);
                            this.show();
                        }
                        this.frame.fail(Some((&refused.words, None)));
                    }
                    Err(why) => {
                        this.set_busy(false);
                        this.frame.fail(Some((&why, None)));
                    }
                }
            },
        );
    }

    /// Straight to the desktop: who made the account needn't type the password again.
    fn log_in(&self) {
        let name = self.questions.answers.borrow().user.clone();
        people::remember(&self.paths.last, &name);
        self.greetd.ask(Ask::LogIn {
            name,
            secret: Secret::copy(self.questions.passwords.login()),
            start: sessions::desktop(),
        });
        self.questions.passwords.clear();
    }

    fn listen(self: &Rc<Self>, told: async_channel::Receiver<Told>) {
        glib::spawn_future_local(async move {
            while let Ok(told) = told.recv().await {
                match told {
                    Told::Message(_) => {}
                    Told::Started => tell("session"),
                    // The login screen can say it, and ask again.
                    Told::Question { .. } | Told::Wrong | Told::Empty | Told::Broken(_) => {
                        eprintln!("skyarch-first-start: no login: {told:?}");
                        tell("login");
                    }
                }
            }
        });
    }
}

impl Front for First {
    const TITLE: &'static str = "The sky";
    const LAYER: Layer = Layer::Background;

    fn is_dark(&self) -> bool {
        self.corner.is_dark()
    }

    fn lines(&self, _: &gtk::Overlay, _: i32) -> usize {
        skyarch_wallpaper::LINES
    }

    fn dress(&self, _: &ApplicationWindow) {}

    fn connect_look(&self, heard: Box<dyn Fn()>) {
        *self.redraw.borrow_mut() = Some(heard);
    }
}

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1).peekable();
    if arguments.peek().is_some_and(|flag| flag == "--version") {
        println!("skyarch-first-start {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    hide_memory("skyarch-first-start");
    let paths = match Paths::from(arguments) {
        Ok(paths) => Cell::new(Some(paths)),
        Err(e) => {
            eprintln!("skyarch-first-start: {e}");
            return ExitCode::from(2);
        }
    };
    let app = gtk::Application::new(
        Some("ai.skyarch.FirstStart"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    app.connect_activate(move |app| {
        let (Some(paths), Some(display)) = (paths.take(), gdk::Display::default()) else {
            return;
        };
        let theme = ui::Theme::install(&format!(
            "{}{}{}{STYLE}",
            skyarch_settings::STYLE,
            skyarch_pages::STYLE,
            skyarch_greeter::STYLE
        ));
        let first = First::new(app, paths, theme);
        Screens::start(app, &display, &first, None);
        let window = first.frame.window().clone();
        Signs::start(&display).watch(&window, move || first.corner.settled());
        window.present();
    });
    // Its own flags aren't GTK's.
    if app.run_with_args::<&str>(&[]) == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
