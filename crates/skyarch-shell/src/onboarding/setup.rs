//! *Set up skyarch*: the window of the first login. Which page comes next, and what counts as done,
//! is `skyarch_setup::first`'s to say; the pages on agents and models are those of the settings.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, Orientation, gio, glib};
use skyarch_settings::agents::AgentsPage;
use skyarch_settings::api::ApiPage;
use skyarch_settings::local::LocalPage;
use skyarch_settings::network::NetworkList;
use skyarch_setup::disclaimer;
use skyarch_setup::first::{Driver, Facts, Opening, Remembered, SetupPage, standing};
use skyarch_setup::flow::{Page, Standing};
use skyarch_setup::system;
use skyarch_system::agents::{Agents, Daemon};
#[cfg(test)]
use skyarch_system::agents::{Listed, MadeUp, Pretended, Program};
use skyarch_system::driver::Graphics1;
use skyarch_system::voice::{Told, Voice, Voice1};
use skyarch_ui::{self as ui, Row, Tone, Variant};

use super::frame::{Act, Frame, page};
use super::graphics::Graphics;
use super::safety::Safety;
use super::speech::{Speech, Spoken};
use super::{Store, notice};
use crate::later::{Say, later};
use crate::watch::{self, Agent};

/// How long to wait for the system to say what is done already, before opening on what is known.
const PATIENCE: Duration = Duration::from_secs(10);

pub struct Setup {
    frame: Rc<Frame>,
    store: Option<Store>,
    remembered: RefCell<Remembered>,
    facts: Cell<Facts>,
    /// The pages asked for; empty for what there is to do.
    wanted: RefCell<Vec<SetupPage>>,
    /// None until it opens.
    opening: RefCell<Option<Opening>>,
    /// The box to tick under the disclaimer.
    agreed: gtk::CheckButton,
    /// Kept for as long as they show: they follow the system.
    networks: Rc<NetworkList>,
    online: gtk::Box,
    harnesses: Rc<AgentsPage>,
    local: Rc<LocalPage>,
    _api: Rc<ApiPage>,
    speech: Rc<Speech>,
    spoken: Rc<Spoken>,
    /// A speech model or a voice is being downloaded.
    downloading: Cell<bool>,
    safety: Rc<Safety>,
    graphics: Rc<Graphics>,
    /// Says that the tour was gone through, and the button that starts it.
    toured: gtk::Box,
    tour: gtk::Button,
    /// The last page: what was set up.
    ready: gtk::Box,
}

impl Setup {
    /// Makes the window, and opens it once the system has said what is done.
    /// `tour` begins the tour of the shortcuts.
    pub fn new(app: &Application, wanted: &[SetupPage], tour: Act) -> Rc<Setup> {
        Setup::with(
            app,
            wanted,
            tour,
            Store::open(),
            Arc::new(Voice1::default()),
            Arc::new(Daemon::default()),
        )
        .with_driver(Driver::here())
    }

    /// Follows the daemon only where there is something to install: most computers have no such card.
    fn with_driver(self: Rc<Self>, driver: Driver) -> Rc<Setup> {
        self.learn(|facts| facts.graphics = driver);
        if driver == Driver::Offered {
            self.graphics.follow();
        }
        self
    }

    fn with(
        app: &Application,
        wanted: &[SetupPage],
        begin: Act,
        store: Option<Store>,
        voice: Arc<dyn Voice>,
        asked: Arc<dyn Agents>,
    ) -> Rc<Setup> {
        let frame = Frame::new(app, "Set up skyarch");
        let toasts = frame.toasts().clone();
        let say: Say = Rc::new(move |text, error| {
            if !text.is_empty() {
                toasts.show(text, if error { Tone::Bad } else { Tone::Plain });
            }
        });

        let (disclaimer, agreed) = notice::disclaimer(true);
        frame.add(SetupPage::Disclaimer, &disclaimer);

        let networks = NetworkList::new(frame.toasts());
        let welcome = page(
            "Welcome to skyarch",
            "Tell this computer what you want, and it does it: opens, finds, writes, changes. A \
             few things make it yours. Each can be skipped, and changed later.",
        );
        let online = ui::notice("You're online.", Tone::Good);
        online.set_visible(false);
        welcome.append(&online);
        welcome.append(networks.root());
        frame.add(SetupPage::Network, &welcome);

        let agents = page(
            "Agents",
            "Claude Code, Codex, Pi, OpenCode and Antigravity can answer for skyarch, with an \
             account or a key of yours. Install any of them here and sign in, or none: skyarch has an agent of \
             its own, which gets its model on the next page.",
        );
        let harnesses = AgentsPage::with(asked.clone(), frame.toasts());
        agents.append(harnesses.root());
        frame.add(SetupPage::Agents, &agents);

        let model = page(
            "skyarch's own agent",
            "It needs a model to think with: one that runs on this computer, or one of a service, with \
             your key. The other agents can use most of them too.",
        );
        model.append(&ui::page_title("Local model"));
        let local = LocalPage::with(asked.clone(), frame.toasts());
        model.append(local.root());
        model.append(&ui::page_title("API models"));
        let api = ApiPage::with(asked, frame.toasts());
        model.append(api.root());
        frame.add(SetupPage::Model, &model);

        let speech = Speech::new(&voice, &say, frame.toasts());
        frame.add(SetupPage::Speech, speech.root());
        let spoken = Spoken::new(&voice, &say, frame.toasts());
        frame.add(SetupPage::Voice, spoken.root());

        let shortcuts = page(
            "Learn the shortcuts",
            "Ten shortcuts are enough for every day: to search, and to move, hide and close windows. The tour has you \
             try them, one at a time, and you can give each other keys as you go.",
        );
        let toured = ui::notice("You took the tour.", Tone::Good);
        toured.set_visible(false);
        shortcuts.append(&toured);
        let tour = ui::button("Start the tour", Variant::Solid);
        tour.set_halign(gtk::Align::Start);
        tour.connect_clicked(move |_| begin());
        shortcuts.append(&tour);
        shortcuts.append(&ui::muted(
            "It has two windows of its own to practise on, on a free workspace. Yours stay as they are, and you come back \
             here at the end. Later you find it in Settings, under Shortcuts.",
        ));

        let graphics = Graphics::new(Arc::new(Graphics1), &say);

        let ready = page("skyarch is ready", "");
        let summary = gtk::Box::new(Orientation::Vertical, 12);
        ready.append(&summary);

        let setup = Rc::new_cyclic(|this: &std::rc::Weak<Setup>| {
            let busy = this.clone();
            let safety = Safety::new(&say, move || {
                busy.upgrade().is_some_and(|setup| setup.is_busy())
            });
            frame.add(SetupPage::Safety, safety.root());
            frame.add(SetupPage::Shortcuts, &shortcuts);
            frame.add(SetupPage::Graphics, graphics.root());
            frame.add(SetupPage::Ready, &ready);
            Setup {
                frame,
                remembered: RefCell::new(store.as_ref().map(Store::read).unwrap_or_default()),
                store,
                facts: Cell::default(),
                wanted: RefCell::new(wanted.to_vec()),
                opening: RefCell::default(),
                agreed,
                networks,
                online,
                harnesses,
                local,
                _api: api,
                speech,
                spoken,
                downloading: Cell::default(),
                safety,
                graphics,
                toured,
                tour,
                ready: summary,
            }
        });
        setup
            .agreed
            .set_active(setup.remembered.borrow().has_agreed());
        setup.connect(&voice);
        setup
    }

    fn connect(self: &Rc<Self>, voice: &Arc<dyn Voice>) {
        let this = Rc::downgrade(self);
        self.frame.connect_back(move || {
            if let Some(this) = this.upgrade() {
                if let Some(opening) = this.opening.borrow_mut().as_mut() {
                    opening.flow.back();
                }
                this.show();
            }
        });
        let this = Rc::downgrade(self);
        self.frame.connect_skip(move || {
            if let Some(this) = this.upgrade() {
                this.skip();
            }
        });
        let this = Rc::downgrade(self);
        self.frame.connect_next(move || {
            if let Some(this) = this.upgrade() {
                this.next();
            }
        });
        let this = Rc::downgrade(self);
        self.agreed.connect_active_notify(move |_| {
            if let Some(this) = this.upgrade() {
                this.show();
            }
        });
        let this = Rc::downgrade(self);
        self.networks.connect_changed(move |online| {
            if let Some(this) = this.upgrade() {
                this.learn(|facts| facts.online = Some(online));
            }
        });
        let this = Rc::downgrade(self);
        self.safety.connect_learned(move || {
            if let Some(this) = this.upgrade() {
                this.remember(|remembered| remembered.learned = true);
                this.show();
            }
        });
        // The lesson stopped the agent: closing the window half way doesn't leave it so. A real stop
        // stays.
        let safety = Rc::downgrade(&self.safety);
        self.frame.window().connect_close_request(move |_| {
            if safety.upgrade().is_some_and(|s| s.has_stopped_it()) {
                later(system::start_daemon, |started| {
                    if let Err(e) = started {
                        eprintln!("skyarch-shell: starting the agent after the lesson: {e}");
                    }
                });
            }
            glib::Propagation::Proceed
        });
        let this = Rc::downgrade(self);
        self.graphics.connect_changed(move || {
            if let Some(this) = this.upgrade() {
                this.learn(|facts| facts.graphics = Driver::here());
            }
        });
        let (this, voice) = (Rc::downgrade(self), voice.clone());
        glib::spawn_future_local(async move {
            let opened = gio::spawn_blocking(move || voice.follow()).await;
            let told = match opened {
                Ok(Ok(told)) => told,
                Ok(Err(error)) => {
                    if let Some(this) = this.upgrade() {
                        this.told(Told::Now(Err(error)));
                    }
                    return;
                }
                Err(_) => return,
            };
            while let Ok(told) = told.recv().await {
                let Some(this) = this.upgrade() else { return };
                this.told(told);
            }
        });
        let this = Rc::downgrade(self);
        glib::timeout_add_local_once(PATIENCE, move || {
            if let Some(this) = this.upgrade() {
                this.open();
            }
        });
    }

    pub fn window(&self) -> &ApplicationWindow {
        self.frame.window()
    }

    /// Brings the window, open already, to the front, on `pages` if any are asked for.
    pub fn present(self: &Rc<Self>, pages: &[SetupPage]) {
        // What is asked for comes after the disclaimer, where that is being read.
        let reads = self.page() == Some(SetupPage::Disclaimer);
        if let Some(first) = pages.first().filter(|_| !reads) {
            *self.wanted.borrow_mut() = pages.to_vec();
            if let Some(opening) = self.opening.borrow_mut().as_mut()
                && !opening.flow.go(*first)
            {
                *opening = Opening::of(pages);
            }
        }
        // Otherwise it opens in a moment.
        if self.opening.borrow().is_some() {
            self.show();
            self.frame.window().present();
        }
    }

    /// Shows the window, on the page there is something to do on.
    fn open(self: &Rc<Self>) {
        if self.opening.borrow().is_some() {
            return;
        }
        let facts = self.facts.get();
        let wanted = self.wanted.borrow().clone();
        let opening = if wanted.is_empty() {
            Opening::new(&facts, &self.remembered.borrow())
        } else {
            Opening::of(&wanted)
        };
        *self.opening.borrow_mut() = Some(opening);
        // Nobody who is online already has to look at networks, unless they came for them.
        let settled = facts.online == Some(true) && wanted.is_empty();
        self.online.set_visible(settled);
        self.networks.root().set_visible(!settled);
        self.show();
        self.frame.window().present();
        // The person may have signed in or out in a terminal since the daemon last asked.
        watch::agents_call("Refresh", (), |_: Result<(), String>| {});
    }

    // What the system says.

    fn learn(self: &Rc<Self>, change: impl FnOnce(&mut Facts)) {
        let before = self.facts.get();
        let mut facts = before;
        change(&mut facts);
        self.facts.set(facts);
        if self.opening.borrow().is_none() {
            // Pages asked for don't depend on what is done.
            if facts.all_known() || !self.wanted.borrow().is_empty() {
                self.open();
            }
        } else if facts != before {
            if facts.online == Some(false) {
                self.online.set_visible(false);
                self.networks.root().set_visible(true);
            }
            self.show();
        }
    }

    pub fn show_agent(self: &Rc<Self>, agent: &Agent) {
        self.safety.show_agent(agent);
        self.learn(|facts| agent_facts(agent, facts));
    }

    fn told(self: &Rc<Self>, told: Told) {
        self.speech.told(&told);
        self.spoken.told(&told);
        if let Told::Now(now) = told {
            self.downloading
                .set(now.as_ref().is_ok_and(|now| now.is_downloading()));
            self.learn(|facts| facts.voice_told(now.as_deref()));
        }
    }

    /// Whether the daemon has something to finish that stopping it would end.
    fn is_busy(&self) -> bool {
        self.downloading.get()
            || self.local.is_busy()
            || self.harnesses.is_busy()
            || self.graphics.is_busy()
    }

    // The person's way through.

    fn page(&self) -> Option<SetupPage> {
        self.opening.borrow().as_ref().map(|o| o.flow.page())
    }

    /// Whether the window has one page only: the one that was asked for.
    fn is_alone(&self) -> bool {
        let opening = self.opening.borrow();
        opening.as_ref().is_some_and(|o| o.flow.pages().len() == 1)
    }

    fn stands(&self, page: SetupPage) -> Standing {
        standing(page, &self.facts.get(), &self.remembered.borrow())
    }

    fn remember(&self, change: impl FnOnce(&mut Remembered)) {
        let mut remembered = self.remembered.borrow_mut();
        change(&mut remembered);
        if let Some(store) = &self.store {
            store.write(&remembered);
        }
    }

    fn show(self: &Rc<Self>) {
        let Some(page) = self.page() else { return };
        if let Some(opening) = self.opening.borrow().as_ref() {
            self.frame
                .show(&opening.flow, |page| self.stands(page) == Standing::Done);
        }
        let settled = matches!(self.stands(page), Standing::Done | Standing::Unable);
        let toured = self.stands(SetupPage::Shortcuts) == Standing::Done;
        self.toured.set_visible(toured);
        self.tour.set_label(if toured {
            "Take it again"
        } else {
            "Start the tour"
        });
        if page == SetupPage::Disclaimer {
            // The one page that can't be skipped: closing the window is the way out.
            let words = if self.is_alone() { "Done" } else { "Next" };
            self.frame.set_next(words, self.agreed.is_active());
            self.frame.set_skip(None);
        } else if self.is_alone() || page == SetupPage::Ready {
            self.frame.set_next("Done", true);
            self.frame.set_skip(None);
        } else {
            self.frame.set_next("Next", settled);
            let words = match page {
                SetupPage::Safety => "Later",
                _ => "Skip",
            };
            self.frame.set_skip((!settled).then_some(words));
        }
        if page == SetupPage::Graphics {
            self.graphics.show(self.facts.get().graphics);
        }
        if page == SetupPage::Ready {
            self.show_ready();
        }
    }

    fn next(self: &Rc<Self>) {
        let Some(page) = self.page() else { return };
        if page == SetupPage::Disclaimer {
            if !self.agreed.is_active() {
                return;
            }
            self.remember(|remembered| remembered.agreed = disclaimer::VERSION);
        }
        if self.stands(page) == Standing::Done {
            self.remember(|remembered| remembered.settle(page));
        }
        self.advance();
    }

    fn skip(self: &Rc<Self>) {
        let Some(page) = self.page() else { return };
        // Not known counts as online: nothing was missing then.
        let online = self.facts.get().online != Some(false);
        self.remember(|remembered| remembered.skip(page, online));
        self.advance();
    }

    fn advance(self: &Rc<Self>) {
        let went = self
            .opening
            .borrow_mut()
            .as_mut()
            .is_some_and(Opening::advance);
        if went {
            self.show();
            return;
        }
        // One page asked for says nothing about the others.
        if self.page() == Some(SetupPage::Ready) {
            self.remember(Remembered::finish);
        }
        self.frame.window().close();
    }

    /// The person went through the tour of the shortcuts.
    pub fn toured(self: &Rc<Self>) {
        self.remember(|remembered| remembered.toured = true);
        self.show();
    }

    /// What was set up and what wasn't, each to go to.
    fn show_ready(self: &Rc<Self>) {
        ui::clear(&self.ready);
        let facts = self.facts.get();
        let thinks = facts.agent == Some(true) || facts.model == Some(true);
        self.ready.append(&ui::muted(if thinks {
            "Press these keys anywhere and say what you want done."
        } else {
            "Without an agent or a model it does simple things: open apps, type, switch windows, \
             change settings. Press these keys anywhere and try “open the browser”."
        }));
        self.ready
            .append(&super::frame::shortcut_keys("conversation"));
        let list = ui::list();
        for page in SetupPage::ALL {
            let listed = !matches!(page, SetupPage::Disclaimer | SetupPage::Ready);
            if !listed || !facts.has(*page) {
                continue;
            }
            let (name, icon) = match page {
                SetupPage::Network => ("Network", "lucide-wifi-symbolic"),
                SetupPage::Agents => ("Agents", "lucide-bot-symbolic"),
                SetupPage::Model => ("skyarch's own agent", "skyarch"),
                SetupPage::Speech => ("Talking to it", "lucide-mic-symbolic"),
                SetupPage::Voice => ("Spoken answers", "lucide-volume-2-symbolic"),
                SetupPage::Safety => ("Staying in charge", "lucide-check-symbolic"),
                SetupPage::Graphics => ("NVIDIA's driver", "lucide-monitor-symbolic"),
                SetupPage::Shortcuts | SetupPage::Disclaimer | SetupPage::Ready => {
                    ("Shortcuts", "lucide-zap-symbolic")
                }
            };
            let words = match self.stands(*page) {
                Standing::Done if *page == SetupPage::Safety => "Done",
                Standing::Done if *page == SetupPage::Shortcuts => "Done",
                Standing::Open if *page == SetupPage::Safety => "Not tried yet",
                Standing::Open | Standing::Skipped if *page == SetupPage::Shortcuts => {
                    "Not tried yet"
                }
                Standing::Done if *page == SetupPage::Graphics => "Used after a restart",
                Standing::Done => "Ready",
                Standing::Unable => "Not available",
                Standing::Open | Standing::Skipped => "Not set up yet",
            };
            let this = Rc::downgrade(self);
            let page = *page;
            let row = Row::new(name, words).with_icon(icon).into_button(move |_| {
                if let Some(this) = this.upgrade() {
                    if let Some(opening) = this.opening.borrow_mut().as_mut() {
                        opening.flow.go(page);
                    }
                    this.show();
                }
            });
            list.append(&row);
        }
        self.ready.append(&list);
        self.ready.append(&ui::muted(
            "All of this is in the settings, whenever you want it.",
        ));
    }
}

#[cfg(test)]
impl Setup {
    /// The window on one of its pages, for the gallery: nothing is remembered, and no voice service
    /// is asked.
    pub fn pictured(
        app: &Application,
        page: SetupPage,
        agent: &Agent,
        (driver, program): &(Driver, Program),
    ) -> Rc<Setup> {
        let voice = Arc::new(skyarch_system::voice::MadeUp::untouched());
        let asked = MadeUp::new(Pretended {
            listed: Some(Listed {
                default: agent.default_agent.clone(),
                agents: agent.agents.clone(),
            }),
            ..Pretended::default()
        });
        let setup = Setup::with(app, &[], Rc::new(|| {}), None, voice, Arc::new(asked));
        setup.learn(|facts| facts.graphics = *driver);
        setup.graphics.told(Some(program));
        setup.show_agent(agent);
        // What comes after the first frame may not be drawn.
        setup.learn(|facts| facts.online = Some(true));
        setup.open();
        if page != SetupPage::Disclaimer {
            setup.remembered.borrow_mut().agreed = disclaimer::VERSION;
            if let Some(opening) = setup.opening.borrow_mut().as_mut() {
                opening.flow.go(page);
            }
        }
        setup.present(&[page]);
        setup
    }
}

/// What the daemon says of the agents and models. What was known stays while it is stopped, as in
/// the lesson, or is still asking the agents.
pub fn agent_facts(agent: &Agent, facts: &mut Facts) {
    if !agent.running {
        return;
    }
    facts.model = Some(!agent.active_model.is_empty());
    let mut harnesses = agent.agents.iter().filter(|a| a.is_harness()).peekable();
    if harnesses.peek().is_some() {
        facts.agent = Some(harnesses.any(|a| a.usable()));
    }
}
