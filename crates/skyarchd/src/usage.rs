//! Records how the user uses their apps, from Hyprland's events: windows opened, and how long
//! each had focus (see `skyarch_apps::usage`). A thread of its own, on its own event stream; what
//! it counts is added to the file once a minute. The file is read again each time, so
//! `skyarch usage off` and `skyarch usage forget` are never overwritten.

use std::collections::HashMap;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use skyarch_apps::Apps;
use skyarch_apps::usage::Usage;
use skyarch_hypr::{Address, Event, EventStream, Instance};

/// How often what was counted is written.
const FLUSH: Duration = Duration::from_secs(60);
/// How often the installed apps are read again, at most, when a window's app isn't known.
const RELOAD: Duration = Duration::from_secs(60);

/// Starts recording. Failing to start is not the daemon's failure: nothing is recorded.
pub fn start(hyprland: Instance) {
    let started = thread::Builder::new().name("usage".into()).spawn(move || {
        if let Err(e) = record(&hyprland) {
            eprintln!("skyarchd: app usage isn't recorded any more: {e}");
        }
    });
    if let Err(e) = started {
        eprintln!("skyarchd: app usage isn't recorded: {e}");
    }
}

/// What is being counted.
#[derive(Debug)]
struct Recorder {
    apps: Apps,
    loaded: Instant,
    /// Each window's app, by desktop file ID.
    windows: HashMap<Address, String>,
    /// The app with focus, and since when.
    focus: Option<(String, Instant)>,
    /// What happened since the last flush.
    delta: Usage,
}

impl Recorder {
    fn new(hyprland: &Instance) -> Recorder {
        let mut recorder = Recorder {
            apps: Apps::load(),
            loaded: Instant::now(),
            windows: HashMap::new(),
            focus: None,
            delta: Usage::default(),
        };
        for window in hyprland.windows().unwrap_or_default() {
            if let Some(id) = recorder.app_of(&window.class) {
                recorder.windows.insert(window.address, id.clone());
                if window.has_focus() {
                    recorder.focus = Some((id, Instant::now()));
                }
            }
        }
        recorder
    }

    /// The desktop file ID of the app a window of `class` belongs to.
    fn app_of(&mut self, class: &str) -> Option<String> {
        if self.apps.for_window(class).is_none() && self.loaded.elapsed() >= RELOAD {
            // Perhaps installed since.
            self.apps = Apps::load();
            self.loaded = Instant::now();
        }
        self.apps.for_window(class).map(|a| a.id.clone())
    }

    fn handle(&mut self, event: Event) {
        let now = SystemTime::now();
        match event {
            Event::WindowOpened { address, class, .. } => {
                if let Some(id) = self.app_of(&class) {
                    self.delta.opened(&id, now);
                    self.windows.insert(address, id);
                }
            }
            Event::WindowClosed { address } => {
                self.windows.remove(&address);
            }
            Event::WindowFocused { address } => {
                self.end_focus();
                self.focus = address
                    .and_then(|a| self.windows.get(&a).cloned())
                    .map(|id| (id, Instant::now()));
            }
            _ => {}
        }
    }

    /// Counts the focus so far, and starts counting again from now.
    fn end_focus(&mut self) {
        if let Some((id, since)) = self.focus.take() {
            self.delta.focused(&id, since.elapsed(), SystemTime::now());
            self.focus = Some((id, Instant::now()));
        }
    }

    /// Adds what was counted to the file, unless recording is off.
    fn flush(&mut self) {
        self.end_focus();
        let delta = std::mem::take(&mut self.delta);
        if delta.apps.is_empty() {
            return;
        }
        let mut saved = Usage::load();
        if !saved.enabled {
            return;
        }
        saved.add(&delta);
        if let Err(e) = saved.save() {
            eprintln!("skyarchd: can't save app usage: {e}");
        }
    }
}

fn record(hyprland: &Instance) -> Result<(), skyarch_hypr::Error> {
    let mut events = EventStream::connect(hyprland)?;
    let mut recorder = Recorder::new(hyprland);
    let mut flush_at = Instant::now() + FLUSH;
    loop {
        match events.next_before(flush_at) {
            Ok(Some(event)) => recorder.handle(event),
            Ok(None) => {}
            Err(e) => {
                recorder.flush();
                return Err(e);
            }
        }
        if Instant::now() >= flush_at {
            recorder.flush();
            flush_at = Instant::now() + FLUSH;
        }
    }
}
