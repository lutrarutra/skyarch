//! The displays, and what was chosen about them, the keyboard, the pointers and the night light,
//! kept and applied again. Hyprland forgets a rule set at run time when it reloads its config or
//! restarts, and a display unplugged and plugged in again comes back as the config says; so the
//! daemon keeps what was chosen, for each display by its connector name, in
//! `$XDG_CONFIG_HOME/skyarch/settings.json`, and applies it when it starts, after every config
//! reload and when a display comes or goes. The user's own Hyprland config is never edited.
//!
//! A new layout is first only tried: nobody may see the picture it gives, so it goes back by
//! itself, here and not in the window that asked, which may be on that display. How it was before is
//! written down first: should the daemon end meanwhile, `skyarchd --put-back`, which systemd runs
//! after it, or the next daemon puts it back ([`recover`]).

use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use skyarch_hypr::{Event, EventStream, Instance, Monitor, lua_string};
use skyarch_system::desktop::{self, Layout, Mode};
use skyarch_system::kept;
use skyarch_tools::control;

use crate::desktop::Error;
use crate::input;
use crate::saved::Saved;
use crate::startup;

/// How long a new layout stays unless it's kept.
const TRY: Duration = Duration::from_secs(15);
/// The display Hyprland makes up while there is none.
const FALLBACK: &str = "FALLBACK";
/// Those that a program had it make up, without a picture anywhere: `HEADLESS-1`.
const HEADLESS: &str = "HEADLESS-";

/// How long to wait before each try to put the displays back: Hyprland may be busy with one that is
/// just coming or going.
const AGAIN: [Duration; 4] = [
    Duration::ZERO,
    Duration::from_millis(100),
    Duration::from_millis(300),
    Duration::from_secs(1),
];

/// Who is told what changed: `displays`, `input`, `night`.
type Tell = Box<dyn Fn(&str) + Send + Sync>;

/// The displays, as they are and as they are tried.
pub struct Displays {
    hyprland: Instance,
    /// How long a try lasts.
    time: Duration,
    /// Where it's written down how the displays were before; none without a runtime directory.
    written: Option<PathBuf>,
    trying: Mutex<Option<Trying>>,
    told: OnceLock<Tell>,
}

impl fmt::Debug for Displays {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Displays")
            .field("trying", &self.trying)
            .finish_non_exhaustive()
    }
}

/// A layout that isn't kept yet.
#[derive(Debug)]
struct Trying {
    /// How it was before the first of them.
    before: Vec<Layout>,
    /// What to keep; none to forget what is kept, and leave them to Hyprland's config.
    asked: Option<Vec<Layout>>,
    /// The displays there were then.
    monitors: Vec<Monitor>,
    /// When it goes back.
    until: Instant,
}

impl Displays {
    pub fn new(hyprland: Instance) -> Arc<Displays> {
        Displays::trying_for(TRY, hyprland, written())
    }

    fn trying_for(time: Duration, hyprland: Instance, written: Option<PathBuf>) -> Arc<Displays> {
        Arc::new(Displays {
            hyprland,
            time,
            written,
            trying: Mutex::default(),
            told: OnceLock::new(),
        })
    }

    pub fn hyprland(&self) -> &Instance {
        &self.hyprland
    }

    /// Who is told of every change; the first stays.
    pub fn tell(&self, tell: Tell) {
        let _ = self.told.set(tell);
    }

    pub fn changed(&self, what: &str) {
        if let Some(tell) = self.told.get() {
            tell(what);
        }
    }

    fn trying(&self) -> MutexGuard<'_, Option<Trying>> {
        self.trying.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is plugged in, and how it's set.
    pub fn read(&self) -> Result<desktop::Displays, Error> {
        Ok(self.read_from(&self.hyprland.all_monitors()?))
    }

    fn read_from(&self, monitors: &[Monitor]) -> desktop::Displays {
        let left = self.trying().as_ref().map(|trying| {
            let left = trying.until.saturating_duration_since(Instant::now());
            left.as_secs_f64().ceil() as u32
        });
        let saved = Saved::load();
        desktop::Displays {
            displays: displays(monitors, &saved),
            trying: left,
            kept: saved.has_displays(),
            problem: Saved::problem(),
        }
    }

    /// Sets the displays as `asked`, and puts them back after a while, unless they are kept or
    /// others are tried until then. For how long that is, in seconds.
    pub fn attempt(self: &Arc<Self>, asked: Vec<Layout>) -> Result<u32, Error> {
        let monitors = self.hyprland.all_monitors()?;
        let now = self.read_from(&monitors);
        check(&asked, &now)?;
        self.try_out(now, monitors, Some(asked))
    }

    /// Does as `asked`, until it's kept or the time is over.
    fn try_out(
        self: &Arc<Self>,
        now: desktop::Displays,
        monitors: Vec<Monitor>,
        asked: Option<Vec<Layout>>,
    ) -> Result<u32, Error> {
        let mut trying = self.trying();
        let before = match trying.as_ref() {
            Some(earlier) => earlier.before.clone(),
            None => now.displays.into_iter().map(|d| d.now).collect(),
        };
        let written = self
            .written
            .as_ref()
            .ok_or("There is no runtime directory")?;
        // Where this fails, an earlier try goes on as it was.
        Before::write(written, &self.hyprland, &before)?;
        let until = Instant::now() + self.time;
        let done = match &asked {
            Some(layouts) => self.hyprland.eval(&rules(layouts)).map_err(Error::from),
            // What is kept isn't applied after it while this is tried.
            None => startup::reload(&self.hyprland).map_err(Error::from),
        };
        if let Err(e) = done {
            // Some of it may be done.
            trying.take();
            let _ = self.put_back(&before);
            return Err(e);
        }
        *trying = Some(Trying {
            before,
            asked,
            monitors,
            until,
        });
        drop(trying);
        let displays = self.clone();
        let waiting = thread::Builder::new()
            .name("display-try".into())
            .spawn(move || {
                thread::sleep(displays.time);
                displays.time_is_over(until);
            });
        if let Err(e) = waiting {
            self.revert()?;
            return Err(e.into());
        }
        self.changed("displays");
        Ok(self.time.as_secs() as u32)
    }

    /// Ends the try that was to last `until`; not when it was kept, or another is tried since.
    fn time_is_over(&self, until: Instant) {
        let mut trying = self.trying();
        let over = trying.take_if(|trying| trying.until == until);
        let done = over.map(|over| self.put_back(&over.before));
        drop(trying);
        if let Some(done) = done {
            self.changed("displays");
            if let Err(e) = done {
                eprintln!("skyarchd: the displays aren't as they were: {e}");
            }
        }
    }

    /// Keeps the layout that is tried; an error when none is anymore.
    pub fn keep(&self) -> Result<(), Error> {
        let mut trying = self.trying();
        let over = trying.take().ok_or("The displays went back already")?;
        let kept = Saved::change(|saved| match &over.asked {
            Some(asked) => saved.keep_displays(&over.before, asked, &over.monitors),
            None => saved.forget_displays(),
        });
        self.forget_written();
        // One may have come or gone meanwhile.
        let applied = apply_displays(&self.hyprland);
        drop(trying);
        self.changed("displays");
        kept.and(applied)
    }

    /// Puts the displays back as they were before the first try; nothing when none is tried.
    pub fn revert(&self) -> Result<(), Error> {
        let mut trying = self.trying();
        let Some(over) = trying.take() else {
            return Ok(());
        };
        let done = self.put_back(&over.before);
        drop(trying);
        self.changed("displays");
        done
    }

    /// Leaves the displays, or the keyboard and the pointers, to Hyprland's own config: what was
    /// chosen about them is forgotten. The displays are only tried like that at first, as with
    /// [`attempt`](Self::attempt).
    pub fn forget(self: &Arc<Self>, what: &str) -> Result<(), Error> {
        match what {
            "displays" => {
                let monitors = self.hyprland.all_monitors()?;
                let now = self.read_from(&monitors);
                self.try_out(now, monitors, None).map(drop)
            }
            "input" => {
                Saved::change(Saved::forget_input)?;
                // What is still kept is applied after it.
                startup::reload(&self.hyprland)?;
                self.changed(what);
                Ok(())
            }
            _ => Err(format!("Nothing is kept about {what}").into()),
        }
    }

    /// Ends a try whose lock the caller holds.
    fn put_back(&self, before: &[Layout]) -> Result<(), Error> {
        // What isn't done stays written down, for the next daemon.
        put_back(&self.hyprland, before)?;
        self.forget_written();
        // What is kept may be about a display that came or went meanwhile.
        apply_displays(&self.hyprland)
    }

    fn forget_written(&self) {
        if let Some(written) = &self.written {
            let _ = fs::remove_file(written);
        }
    }

    /// Applies what is kept where it differs from what is.
    fn apply(&self) -> Result<(), Error> {
        // Both, whatever becomes of the other.
        let input = input::apply(&self.hyprland, &Saved::load());
        let mut trying = self.trying();
        let displays = match trying.as_ref() {
            None => apply_displays(&self.hyprland),
            // What came or went may be what is tried; but nobody can answer without a picture.
            Some(_) if self.hyprland.all_monitors()?.iter().any(shows) => Ok(()),
            Some(_) => match trying.take() {
                Some(over) => self.put_back(&over.before),
                None => Ok(()),
            },
        };
        drop(trying);
        input.and(displays)
    }
}

/// Applies what is kept of the displays, for while nothing is tried.
fn apply_displays(hyprland: &Instance) -> Result<(), Error> {
    let saved = Saved::load();
    if saved.has_displays() {
        let monitors = hyprland.all_monitors()?;
        for code in plan(&saved, &monitors) {
            hyprland.eval(&code)?;
        }
    }
    Ok(())
}

/// How the displays were before a try, for when the daemon ends during it.
#[derive(Debug, Serialize, Deserialize)]
struct Before {
    /// The folder of the Hyprland they are in: another one has nothing to do with it.
    hyprland: PathBuf,
    layouts: Vec<Layout>,
}

/// Where it is: beside the daemon's socket, in a directory only the user can enter.
fn written() -> Option<PathBuf> {
    Some(control::socket_path()?.with_file_name("displays-before.json"))
}

impl Before {
    fn write(path: &Path, hyprland: &Instance, layouts: &[Layout]) -> Result<(), Error> {
        let before = Before {
            hyprland: hyprland.dir().to_owned(),
            layouts: layouts.to_owned(),
        };
        Ok(kept::write(path, &serde_json::to_vec(&before)?)?)
    }
}

/// Puts the displays back if a daemon ended during a try, whether it could or not.
pub fn recover() -> Result<(), Error> {
    written().map_or(Ok(()), |path| recover_from(&path))
}

fn recover_from(path: &Path) -> Result<(), Error> {
    let bytes = match fs::read(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        bytes => bytes?,
    };
    let before: Before = match serde_json::from_slice(&bytes) {
        Ok(before) => before,
        Err(e) => {
            // It won't be better the next time.
            fs::remove_file(path)?;
            return Err(e.into());
        }
    };
    let hyprland = Instance::at(before.hyprland);
    // Of a session that is over: the next one starts as its config says. A Hyprland that crashed
    // leaves its socket behind.
    match hyprland.all_monitors() {
        Err(skyarch_hypr::Error::Io { source, .. })
            if [ErrorKind::NotFound, ErrorKind::ConnectionRefused].contains(&source.kind()) => {}
        _ => {
            put_back(&hyprland, &before.layouts)?;
            apply_displays(&hyprland)?;
        }
    }
    Ok(fs::remove_file(path)?)
}

/// Whether there is a picture on it.
fn shows(monitor: &Monitor) -> bool {
    monitor.name != FALLBACK && !monitor.disabled
}

/// Sets the displays as they were `before`, trying a few times.
fn put_back(hyprland: &Instance, before: &[Layout]) -> Result<(), Error> {
    let mut done = Ok(());
    for wait in AGAIN {
        thread::sleep(wait);
        done = hyprland
            .all_monitors()
            .and_then(|monitors| hyprland.eval(&rules(&visible(before, &monitors))));
        if done.is_ok() {
            break;
        }
    }
    Ok(done?)
}

/// `before`, but for a picture on one of the displays that are there now: those that were off come
/// on if the others went.
fn visible(before: &[Layout], monitors: &[Monitor]) -> Vec<Layout> {
    let there = |name: &str| monitors.iter().any(|m| m.name == name);
    let mut layouts = before.to_vec();
    for layout in &mut layouts {
        if layout
            .mirror
            .as_deref()
            .is_some_and(|source| !there(source))
        {
            layout.mirror = None;
        }
    }
    let new = |m: &&Monitor| !before.iter().any(|layout| layout.name == m.name);
    let seen = layouts.iter().any(|l| l.placed() && there(&l.name))
        || monitors.iter().filter(new).any(shows);
    if !seen {
        for layout in &mut layouts {
            layout.on = true;
        }
    }
    layouts
}

/// Every display for the settings: those plugged in, and those kept off that Hyprland doesn't
/// speak of, since it doesn't of one that was off when it was plugged in.
fn displays(monitors: &[Monitor], saved: &Saved) -> Vec<desktop::Display> {
    let mut list: Vec<desktop::Display> = monitors
        .iter()
        .filter(|m| m.name != FALLBACK)
        .map(|monitor| {
            let mut now = layout(monitor, monitors);
            let mut modes: Vec<Mode> = Vec::new();
            for mode in monitor
                .available_modes
                .iter()
                .filter_map(|m| Mode::parse(m))
            {
                if !modes.iter().any(|known| known.is(&mode)) {
                    modes.push(mode);
                }
            }
            if now.mode.width == 0 {
                // It's off.
                let kept = saved
                    .display(&monitor.name, monitors)
                    .and_then(|kept| kept.mode);
                now.mode = kept.or(modes.first().copied()).unwrap_or(now.mode);
            } else if !modes.iter().any(|mode| mode.is(&now.mode)) {
                modes.insert(0, now.mode);
            }
            desktop::Display {
                title: title(&monitor.name, &monitor.make, &monitor.model),
                modes,
                now,
            }
        })
        .collect();
    for (name, kept) in saved.gone(monitors) {
        let listed = kept.on != Some(false) || list.iter().any(|display| display.now.name == name);
        if !listed {
            let (x, y) = kept.place.unwrap_or_default();
            let said = |text: &Option<String>| text.clone().unwrap_or_default();
            list.push(desktop::Display {
                title: title(name, &said(&kept.make), &said(&kept.model)),
                modes: Vec::new(),
                now: Layout {
                    name: name.to_owned(),
                    on: false,
                    mode: kept.mode.unwrap_or(Mode {
                        width: 0,
                        height: 0,
                        refresh: 0.0,
                    }),
                    x,
                    y,
                    scale: kept.scale.unwrap_or(1.0),
                    turn: kept.turn.unwrap_or(0),
                    mirror: None,
                },
            });
        }
    }
    list.sort_by_key(|display| (!built_in(&display.now.name), display.now.name.clone()));
    list
}

fn built_in(connector: &str) -> bool {
    ["eDP", "LVDS", "DSI"]
        .iter()
        .any(|kind| connector.starts_with(kind))
}

/// What to call it: its maker and model as it says them, or its connector.
fn title(connector: &str, make: &str, model: &str) -> String {
    if built_in(connector) {
        return "Built-in display".into();
    }
    let said = format!("{} {}", make.trim(), model.trim());
    match said.trim() {
        "" => connector.into(),
        said => said.into(),
    }
}

/// How `monitor` is set.
fn layout(monitor: &Monitor, monitors: &[Monitor]) -> Layout {
    let source = monitor.mirrors().then(|| {
        let id: i64 = monitor.mirror_of.parse().ok()?;
        monitors.iter().find(|m| m.id == id)
    });
    Layout {
        name: monitor.name.clone(),
        on: !monitor.disabled,
        mode: Mode {
            width: monitor.width,
            height: monitor.height,
            refresh: monitor.refresh_rate,
        },
        x: monitor.x,
        y: monitor.y,
        scale: monitor.scale,
        turn: monitor.transform,
        mirror: source.flatten().map(|m| m.name.clone()),
    }
}

/// Whether `asked` can be: of displays there are, in modes they have, with a picture left to see.
fn check(asked: &[Layout], now: &desktop::Displays) -> Result<(), Error> {
    for layout in asked {
        let name = &layout.name;
        let display = now
            .displays
            .iter()
            .find(|d| d.now.name == *name)
            .ok_or_else(|| format!("There is no display {name}"))?;
        let known = display.modes.is_empty() || display.modes.iter().any(|m| m.is(&layout.mode));
        if !known {
            return Err(format!("{} hasn't got that resolution", display.title).into());
        }
        if !(0.5..=4.0).contains(&layout.scale) || layout.turn > 7 {
            return Err(format!("{} can't be scaled or turned like that", display.title).into());
        }
        if let Some(source) = &layout.mirror
            && !asked.iter().any(|l| l.name == *source && l.placed())
        {
            return Err(format!("{source} has no picture of its own to show").into());
        }
    }
    if !asked.iter().any(Layout::placed) {
        return Err("One display has to stay on".into());
    }
    Ok(())
}

/// Hyprland's rules for `layouts`, those that are off last: another is on by then.
fn rules(layouts: &[Layout]) -> String {
    let (on, off): (Vec<&Layout>, Vec<&Layout>) = layouts.iter().partition(|l| l.on);
    let rules: Vec<String> = on.into_iter().chain(off).map(|l| rule(l, true)).collect();
    rules.join(" ")
}

/// Hyprland's rule for one, everything in it: what a rule leaves out stays as the one before had
/// it. One that isn't `placed` goes where there is room.
fn rule(layout: &Layout, placed: bool) -> String {
    let output = lua_string(&layout.name);
    if !layout.on {
        return format!("hl.monitor({{ output = {output}, disabled = true }})");
    }
    let Mode {
        width,
        height,
        refresh,
    } = layout.mode;
    let position = if placed && layout.mirror.is_none() {
        format!("{}x{}", layout.x, layout.y)
    } else {
        "auto".into()
    };
    format!(
        "hl.monitor({{ output = {output}, disabled = false, mode = {}, position = {}, \
         scale = {}, transform = {}, mirror = {} }})",
        // Unknown of one that was never on.
        lua_string(&match width {
            0 => "preferred".into(),
            width => format!("{width}x{height}@{refresh:.2}"),
        }),
        lua_string(&position),
        layout.scale,
        layout.turn,
        lua_string(layout.mirror.as_deref().unwrap_or("")),
    )
}

/// The rules to send: one for each kept display that is plugged in and differs from what is kept.
/// A mirror whose source isn't plugged in is left out, as is a mode the display hasn't got
/// (another may be on that connector now); and a display that is kept off is on while there is
/// no other.
fn plan(saved: &Saved, monitors: &[Monitor]) -> Vec<String> {
    let off = |name: &str| {
        let kept = saved.display(name, monitors);
        kept.is_some_and(|kept| kept.on == Some(false))
    };
    let another = monitors
        .iter()
        .any(|m| shows(m) && !m.name.starts_with(HEADLESS) && !off(&m.name));
    let mut rules: Vec<String> = monitors
        .iter()
        .filter_map(|monitor| {
            let kept = saved.display(&monitor.name, monitors)?;
            let now = layout(monitor, monitors);
            let on = match kept.on {
                Some(on) => on || !another,
                None => now.on,
            };
            let modes = &monitor.available_modes;
            let has = |mode: &Mode| {
                modes.is_empty()
                    || modes
                        .iter()
                        .filter_map(|m| Mode::parse(m))
                        .any(|m| m.is(mode))
            };
            let source = |name: &&String| {
                let source = monitors.iter().find(|m| m.name == **name);
                source.is_some_and(|m| !m.disabled)
            };
            let place = kept.place.unwrap_or((now.x, now.y));
            let wanted = Layout {
                name: now.name.clone(),
                on,
                mode: kept.mode.filter(has).unwrap_or(now.mode),
                x: place.0,
                y: place.1,
                scale: kept.scale.unwrap_or(now.scale),
                turn: kept.turn.unwrap_or(now.turn),
                mirror: match &kept.mirror {
                    Some(name) => Some(name).filter(source).cloned(),
                    None => now.mirror.clone(),
                },
            };
            let placed = kept.place.is_some() || now.placed();
            (!same(&wanted, &now)).then(|| rule(&wanted, placed))
        })
        .collect();
    if !another {
        // Those that Hyprland doesn't speak of.
        let gone = saved.gone(monitors).into_iter();
        let off = gone.filter(|(_, kept)| kept.on == Some(false));
        rules.extend(off.map(|(name, _)| {
            format!(
                "hl.monitor({{ output = {}, disabled = false }})",
                lua_string(name)
            )
        }));
    }
    rules
}

fn same(wanted: &Layout, now: &Layout) -> bool {
    if !wanted.on || !now.on {
        return wanted.on == now.on;
    }
    let place = |l: &Layout| l.mirror.is_none().then_some((l.x, l.y));
    wanted.mode.is(&now.mode)
        && (wanted.scale - now.scale).abs() < 0.01
        && wanted.turn == now.turn
        && wanted.mirror == now.mirror
        && place(wanted) == place(now)
}

/// Applies the kept settings now, and again after every config reload and when a display comes or
/// goes; `outputs` is called after the latter. Failing is not the daemon's failure: the displays
/// stay as Hyprland has them.
pub fn start(displays: Arc<Displays>, outputs: impl Fn() + Send + 'static) {
    let started = thread::Builder::new()
        .name("displays".into())
        .spawn(move || {
            let apply = || {
                if let Err(e) = displays.apply() {
                    eprintln!("skyarchd: the kept settings of displays and keyboard: {e}");
                }
            };
            apply();
            let events = match EventStream::connect(&displays.hyprland) {
                Ok(events) => events,
                Err(e) => {
                    eprintln!("skyarchd: display settings aren't applied again: {e}");
                    return;
                }
            };
            for event in events {
                match event {
                    Ok(Event::ConfigReloaded) => {
                        apply();
                        displays.changed("displays");
                        displays.changed("input");
                        displays.changed("shortcuts");
                    }
                    Ok(Event::MonitorAdded { .. } | Event::MonitorRemoved { .. }) => {
                        apply();
                        outputs();
                        displays.changed("displays");
                    }
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("skyarchd: display settings aren't applied again: {e}");
                        return;
                    }
                }
            }
        });
    if let Err(e) = started {
        eprintln!("skyarchd: display settings aren't applied again: {e}");
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc::Receiver;

    use serde_json::json;

    use super::*;

    fn monitor(id: i64, name: &str, scale: f64, mirror_of: &str) -> Monitor {
        serde_json::from_value(json!({
            "id": id, "name": name, "description": "", "width": 1920, "height": 1080,
            "refreshRate": 60.0, "x": 0, "y": 0, "scale": scale, "transform": 0,
            "focused": id == 0, "disabled": false, "mirrorOf": mirror_of,
            "activeWorkspace": { "id": 1, "name": "1" },
        }))
        .unwrap()
    }

    fn saved(entries: &[(&str, Option<f64>, Option<&str>)]) -> Saved {
        let mut saved = Saved::default();
        for (name, scale, mirror) in entries {
            saved.change_display(name, &[], |kept| {
                (kept.scale, kept.mirror) = (*scale, mirror.map(str::to_owned));
            });
        }
        saved
    }

    #[test]
    fn only_what_differs_is_sent() {
        let monitors = [
            monitor(0, "eDP-1", 1.5, "none"),
            monitor(1, "HDMI-A-1", 1.0, "0"),
        ];
        // Both as kept: nothing to do.
        let kept = saved(&[
            ("eDP-1", Some(1.5), None),
            ("HDMI-A-1", None, Some("eDP-1")),
        ]);
        assert!(plan(&kept, &monitors).is_empty());
        // The config reload put the scale back to 1: it is set again.
        let reloaded = [
            monitor(0, "eDP-1", 1.0, "none"),
            monitor(1, "HDMI-A-1", 1.0, "0"),
        ];
        let sent = plan(&kept, &reloaded);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("scale = 1.5"), "{}", sent[0]);
    }

    #[test]
    fn a_mirror_of_a_display_not_plugged_in_is_left_out() {
        let monitors = [monitor(1, "HDMI-A-1", 1.0, "none")];
        let kept = saved(&[("HDMI-A-1", None, Some("eDP-1"))]);
        assert!(plan(&kept, &monitors).is_empty());
        // A display that isn't kept is left as it is.
        assert!(plan(&saved(&[("DP-3", Some(2.0), None)]), &monitors).is_empty());
    }

    fn plugged(name: &str, id: i64, disabled: bool) -> Monitor {
        let mut monitor = monitor(id, name, 1.0, "none");
        monitor.disabled = disabled;
        monitor.available_modes = ["1920x1080@60.00Hz", "1280x720@59.94Hz", "1280x720@59.94Hz"]
            .map(str::to_owned)
            .into();
        monitor
    }

    #[test]
    fn a_kept_layout_comes_back() {
        let monitors = [plugged("DP-1", 0, false), plugged("DP-2", 1, false)];
        let now = displays(&monitors, &Saved::default());
        assert_eq!(now[0].modes.len(), 2);
        let before: Vec<Layout> = now.into_iter().map(|d| d.now).collect();
        let mut asked = before.clone();
        asked[0].mode = Mode::parse("1280x720@59.94Hz").unwrap();
        asked[1].turn = 1;
        (asked[1].x, asked[1].y) = (1280, 0);
        let kept = |layouts: &[Layout]| {
            let mut saved = Saved::default();
            saved.keep_displays(&before, layouts, &monitors);
            saved
        };
        assert_eq!(
            plan(&kept(&asked), &monitors),
            [
                r#"hl.monitor({ output = "DP-1", disabled = false, mode = "1280x720@59.94", position = "0x0", scale = 1, transform = 0, mirror = "" })"#,
                r#"hl.monitor({ output = "DP-2", disabled = false, mode = "1920x1080@60.00", position = "1280x0", scale = 1, transform = 1, mirror = "" })"#,
            ]
        );
        // Only what was changed is kept: the config may change the rest.
        let entries = kept(&asked);
        let first = entries.display("DP-1", &monitors).unwrap();
        assert!(first.mode.is_some() && first.scale.is_none() && first.place.is_none());
        let second = entries.display("DP-2", &monitors).unwrap();
        assert_eq!((second.turn, second.place), (Some(1), Some((1280, 0))));
        assert!(second.mode.is_none() && second.on.is_none() && second.mirror.is_none());
        // Another display on that connector, without that mode, keeps its own.
        asked[0].mode = Mode::parse("3840x2160@60.00Hz").unwrap();
        assert!(plan(&kept(&asked[..1]), &monitors).is_empty());
    }

    #[test]
    fn a_display_that_is_off_comes_on_when_it_is_the_only_one() {
        let mut saved = Saved::default();
        saved.change_display("DP-2", &[], |kept| {
            (kept.on, kept.mode) = (Some(false), Mode::parse("1920x1080@60.00Hz"));
        });
        let off = [r#"hl.monitor({ output = "DP-2", disabled = true })"#];
        let both = [plugged("DP-1", 0, false), plugged("DP-2", 1, false)];
        assert_eq!(plan(&saved, &both), off);
        let alone = plan(&saved, &[plugged("DP-2", 1, true)]);
        assert!(alone[0].contains("disabled = false"), "{alone:?}");
        assert!(plan(&saved, &[plugged("DP-2", 1, false)]).is_empty());
        // Nobody sees what is on this one.
        let headless = [plugged("HEADLESS-1", 0, false), plugged("DP-2", 1, true)];
        assert_eq!(plan(&saved, &headless), alone);
        // Also when Hyprland doesn't speak of it.
        assert_eq!(
            plan(&saved, &[]),
            [r#"hl.monitor({ output = "DP-2", disabled = false })"#]
        );
        let one = [plugged("DP-1", 0, false)];
        assert!(plan(&saved, &one).is_empty());
        // The settings have it, to turn it on.
        let shown = displays(&one, &saved);
        assert_eq!((shown.len(), shown[1].now.on), (2, false));
    }

    /// A Hyprland with the displays of the first given, and what it's told to do.
    fn hyprland(name: &str, has: &Arc<Mutex<Vec<Monitor>>>) -> (Instance, Receiver<String>) {
        let dir = format!("skyarch-displays-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(dir);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let instance = Instance::at(dir);
        let listener = UnixListener::bind(instance.request_socket()).unwrap();
        let (told, tells) = std::sync::mpsc::channel();
        let has = has.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = [0; 4096];
                let length = stream.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..length]).into_owned();
                let reply = if request.contains("monitors") {
                    serde_json::to_string(&*has.lock().unwrap()).unwrap()
                } else {
                    // Whether the key to dictate with is free is only a question.
                    if !request.ends_with("binds") {
                        let _ = told.send(request);
                    }
                    "ok".into()
                };
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        (instance, tells)
    }

    fn has(monitors: &[Monitor]) -> Arc<Mutex<Vec<Monitor>>> {
        Arc::new(Mutex::new(monitors.to_vec()))
    }

    fn until(displays: &Displays) -> Instant {
        displays.trying().as_ref().unwrap().until
    }

    fn trying_for(millis: u64, hyprland: Instance) -> Arc<Displays> {
        let written = hyprland.dir().join("before.json");
        Displays::trying_for(Duration::from_millis(millis), hyprland, Some(written))
    }

    #[test]
    fn a_daemon_that_ends_during_a_try_leaves_it_to_the_next() {
        let one = has(&[plugged("DP-1", 0, false)]);
        let (hyprland, tells) = hyprland("ended", &one);
        // Longer than the test: this daemon never gets to it.
        let displays = trying_for(600_000, hyprland);
        let written = displays.written.clone().unwrap();
        recover_from(&written).unwrap();
        let mut asked = displays.read().unwrap().displays.remove(0).now;
        asked.mode = Mode::parse("1280x720@59.94Hz").unwrap();
        displays.attempt(vec![asked.clone()]).unwrap();
        assert!(tells.recv().unwrap().contains("1280x720"));
        recover_from(&written).unwrap();
        assert!(tells.recv().unwrap().contains("1920x1080"));
        assert!(!written.exists());

        // One whose Hyprland crashed, or that is no JSON, isn't looked at again and again.
        let crashed = displays.hyprland().dir().join("crashed");
        fs::create_dir(&crashed).unwrap();
        let crashed = Instance::at(crashed);
        drop(UnixListener::bind(crashed.request_socket()).unwrap());
        Before::write(&written, &crashed, &[]).unwrap();
        recover_from(&written).unwrap();
        assert!(!written.exists());
        fs::write(&written, "{").unwrap();
        assert!(recover_from(&written).is_err());
        assert!(!written.exists());

        // Neither one that was put back, nor one of a session that is over.
        displays.revert().unwrap();
        assert!(tells.recv().unwrap().contains("1920x1080"));
        displays.attempt(vec![asked]).unwrap();
        assert!(tells.recv().unwrap().contains("1280x720"));
        displays.revert().unwrap();
        assert!(!written.exists());
        assert!(tells.recv().unwrap().contains("1920x1080"));
        let gone = Instance::at(displays.hyprland().dir().join("gone"));
        Before::write(&written, &gone, &[]).unwrap();
        recover_from(&written).unwrap();
        assert!(!written.exists());
        assert!(tells.try_recv().is_err());
        fs::remove_dir_all(displays.hyprland().dir()).unwrap();
    }

    #[test]
    fn a_display_that_goes_during_a_try_leaves_a_picture() {
        let both = has(&[plugged("eDP-1", 0, true), plugged("DP-1", 1, false)]);
        let (hyprland, tells) = hyprland("gone", &both);
        let displays = trying_for(600_000, hyprland);
        let now = displays.read().unwrap().displays;
        let mut asked: Vec<Layout> = now.into_iter().map(|d| d.now).collect();
        asked[1].mode = Mode::parse("1280x720@59.94Hz").unwrap();

        // Another one stays: the try goes on.
        displays.attempt(asked.clone()).unwrap();
        assert!(tells.recv().unwrap().contains("1280x720"));
        displays.apply().unwrap();
        assert!(displays.read().unwrap().trying.is_some());
        // The only one that was on goes: over at once, and the built-in one comes on.
        both.lock().unwrap().pop();
        displays.apply().unwrap();
        assert_eq!(displays.read().unwrap().trying, None);
        let lit = r#"output = "eDP-1", disabled = false"#;
        let told = tells.recv().unwrap();
        assert!(
            told.contains(lit) && !told.contains("disabled = true"),
            "{told}"
        );

        // The same where the event is missed until the time is over.
        *both.lock().unwrap() = vec![plugged("eDP-1", 0, true), plugged("DP-1", 1, false)];
        displays.attempt(asked).unwrap();
        assert!(tells.recv().unwrap().contains("1280x720"));
        both.lock().unwrap().pop();
        displays.time_is_over(until(&displays));
        assert!(tells.recv().unwrap().contains(lit));
        fs::remove_dir_all(displays.hyprland().dir()).unwrap();
    }

    #[test]
    fn what_is_only_tried_goes_back() {
        let one = has(&[plugged("DP-1", 0, false)]);
        let (hyprland, tells) = hyprland("try", &one);
        let displays = trying_for(600_000, hyprland.clone());
        let mut small = displays.read().unwrap().displays.remove(0).now;
        small.mode = Mode::parse("1280x720@59.94Hz").unwrap();
        let small = vec![small];
        displays.attempt(small.clone()).unwrap();
        assert!(displays.read().unwrap().trying.is_some());
        assert!(tells.recv().unwrap().contains("1280x720"));
        // A second one within that time: back to what was before both, once, after its own time.
        let first = until(&displays);
        displays.attempt(small.clone()).unwrap();
        assert!(tells.recv().unwrap().contains("1280x720"));
        displays.time_is_over(first);
        assert!(displays.read().unwrap().trying.is_some());
        assert!(tells.try_recv().is_err());
        displays.time_is_over(until(&displays));
        assert!(tells.recv().unwrap().contains("1920x1080"));
        assert_eq!(displays.read().unwrap().trying, None);
        assert!(displays.keep().is_err());
        // Nothing left to put back.
        displays.revert().unwrap();
        assert!(tells.try_recv().is_err());

        // One that can't be written down leaves the one before as it is.
        displays.attempt(small.clone()).unwrap();
        assert!(tells.recv().unwrap().contains("1280x720"));
        let written = displays.written.clone().unwrap();
        fs::remove_file(&written).unwrap();
        fs::create_dir(&written).unwrap();
        assert!(displays.attempt(small.clone()).is_err());
        assert!(displays.read().unwrap().trying.is_some());
        fs::remove_dir(&written).unwrap();
        displays.revert().unwrap();
        assert!(tells.recv().unwrap().contains("1920x1080"));

        // Nobody has to say that the time is over.
        let displays = trying_for(1, hyprland);
        displays.attempt(small).unwrap();
        assert!(tells.recv().unwrap().contains("1280x720"));
        assert!(tells.recv().unwrap().contains("1920x1080"));
        fs::remove_dir_all(displays.hyprland().dir()).unwrap();
    }

    #[test]
    fn what_was_chosen_is_forgotten_once_that_is_kept() {
        // The tests share a settings file: no other has this connector.
        let (hyprland, tells) = hyprland("forget", &has(&[plugged("DP-7", 0, false)]));
        let displays = trying_for(600_000, hyprland);
        let mut asked = displays.read().unwrap().displays.remove(0).now;
        asked.turn = 2;
        displays.attempt(vec![asked]).unwrap();
        assert!(tells.recv().unwrap().contains("transform = 2"));
        displays.keep().unwrap();
        // This Hyprland still has it upright.
        assert!(tells.recv().unwrap().contains("transform = 2"));
        assert!(displays.read().unwrap().kept);

        // Only tried: the reload doesn't bring the kept ones back meanwhile, and they are kept.
        displays.forget("displays").unwrap();
        assert!(tells.recv().unwrap().ends_with("reload"));
        displays.apply().unwrap();
        let now = displays.read().unwrap();
        assert!(now.trying.is_some() && now.kept);
        displays.time_is_over(until(&displays));
        assert!(tells.recv().unwrap().contains("transform = 0"));
        assert!(tells.recv().unwrap().contains("transform = 2"));
        assert!(displays.read().unwrap().kept);

        displays.forget("displays").unwrap();
        assert!(tells.recv().unwrap().ends_with("reload"));
        displays.keep().unwrap();
        let now = displays.read().unwrap();
        assert_eq!((now.trying, now.kept), (None, false));
        assert!(displays.forget("night").is_err());
        assert!(tells.try_recv().is_err());
        fs::remove_dir_all(displays.hyprland().dir()).unwrap();
    }

    #[test]
    fn a_layout_that_shows_nothing_is_refused() {
        let now = desktop::Displays {
            displays: displays(
                &[plugged("DP-1", 0, false), plugged("DP-2", 1, false)],
                &Saved::default(),
            ),
            trying: None,
            kept: false,
            problem: String::new(),
        };
        let asked = |change: fn(&mut Vec<Layout>)| {
            let mut layouts: Vec<Layout> = now.displays.iter().map(|d| d.now.clone()).collect();
            change(&mut layouts);
            check(&layouts, &now).is_ok()
        };
        assert!(asked(|_| {}));
        assert!(asked(|l| l[0].on = false));
        assert!(asked(|l| l[1].mirror = Some("DP-1".into())));
        assert!(!asked(|l| l.iter_mut().for_each(|l| l.on = false)));
        assert!(!asked(|l| l[1].mirror = Some("DP-2".into())));
        assert!(!asked(|l| {
            l[0].on = false;
            l[1].mirror = Some("DP-1".into());
        }));
        assert!(!asked(|l| l[0].mode.width = 5000));
        assert!(!asked(|l| l[0].scale = 40.0));
        assert!(!asked(|l| l[0].name = "DP-9".into()));
    }
}
