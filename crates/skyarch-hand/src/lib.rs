//! The hand over what can be clicked, in every program's windows.
//!
//! Most programs keep the arrow over their buttons. Where one asks for the plain arrow, `hyprland-skyarch` asks as the
//! pointer slows down what is under it ([`skyarch_hypr::Event::UnderPointer`]), and this looks it up in the
//! accessibility tree and answers with the control's place. Hyprland shows the hand there, and takes it away by itself as
//! soon as the pointer leaves that place, the program wants another shape, or something else has the pointer. So
//! a program that answers late or never costs nobody else anything: there is no hand then.
//!
//! It has a thread and connections of its own, writes nothing down. It asks what a thing is, where, and whether it is on, not
//! what it is called or says; only of a program with several windows it reads their titles, to tell them apart.

mod find;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use find::{Finder, Place, Toolkit};
use skyarch_a11y::{A11y, Node};
use skyarch_hypr::{Address, Event, EventStream, Instance, UnderPointer, Window};

/// How long a program has for one answer. Working ones take 1 to 5 ms.
const WITHIN: Duration = Duration::from_millis(60);
/// How long one that didn't answer in that time is left alone, and at most, as it doubles.
const LEFT_ALONE: Duration = Duration::from_secs(2);
const MOST_ALONE: Duration = Duration::from_secs(120);
/// How often a window without a tree is looked at again: a program may still be starting.
const NO_TREE: Duration = Duration::from_secs(5);
/// What is still to be read is an older question: the newest counts.
const DRAIN: Duration = Duration::from_millis(1);
/// How many unanswered questions Hyprland may have left out while this was held up. It stops at 40.
const LEFT_OUT: u32 = 30;

/// Shows the hand while it is on.
#[derive(Debug, Default)]
pub struct Hand {
    on: Arc<AtomicBool>,
    runs: Arc<Mutex<bool>>,
}

impl Hand {
    pub fn new() -> Hand {
        Hand::default()
    }

    /// Whether the hand shows. This returns at once.
    pub fn set_on(&self, on: bool) {
        if self.on.swap(on, Ordering::SeqCst) == on {
            return;
        }
        let (wanted, runs) = (self.on.clone(), self.runs.clone());
        // Without a thread there is no hand.
        let _ = std::thread::Builder::new()
            .name("hand".into())
            .spawn(move || {
                {
                    let mut runs = runs.lock().unwrap_or_else(PoisonError::into_inner);
                    if *runs || !wanted.load(Ordering::SeqCst) {
                        if let Ok(hyprland) = Instance::find() {
                            // An older Hyprland knows no such thing.
                            let _ = hyprland.ask_under_pointer(wanted.load(Ordering::SeqCst));
                        }
                        return;
                    }
                    *runs = true;
                }
                // It ends with Hyprland, or where that has no such thing.
                let _ = answer(&wanted);
                *runs.lock().unwrap_or_else(PoisonError::into_inner) = false;
            });
    }
}

fn answer(wanted: &AtomicBool) -> Result<(), Box<dyn std::error::Error>> {
    let hyprland = Instance::find()?;
    if !hyprland.version()?.shows_hand() {
        return Ok(());
    }
    let mut events = EventStream::connect(&hyprland)?;
    let mut windows = Windows {
        bus: A11y::connect_within(WITHIN)?,
        known: HashMap::new(),
    };
    hyprland.ask_under_pointer(wanted.load(Ordering::SeqCst))?;
    let mut answered = 0;
    while let Some(event) = events.next() {
        let mut question = windows.hear(event?);
        while question.is_some() {
            match events.next_before(Instant::now() + DRAIN)? {
                Some(event) => question = windows.hear(event).or(question),
                None => break,
            }
        }
        let Some(asked) = question.filter(|_| wanted.load(Ordering::SeqCst)) else {
            continue;
        };
        let found = windows.look(&hyprland, &asked);
        let place = match found {
            Found::Control(place) => Some(place),
            Found::Nothing | Found::NoTree => None,
        };
        // It says so if the question is out of date, which is no matter.
        let _ = hyprland.hand_over(asked.serial, place, found == Found::NoTree);
        if asked.serial.wrapping_sub(answered) > LEFT_OUT {
            hyprland.ask_under_pointer(wanted.load(Ordering::SeqCst))?;
        }
        answered = asked.serial;
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Found {
    Control(Place),
    Nothing,
    /// Its program tells nothing.
    NoTree,
}

struct Windows {
    bus: A11y,
    known: HashMap<Address, Known>,
}

/// What is known of a window.
struct Known {
    finder: Option<Finder>,
    /// It isn't asked before.
    from: Instant,
    alone: Duration,
}

impl Windows {
    /// Takes note of `event`, and gives the question it is.
    fn hear(&mut self, event: Event) -> Option<UnderPointer> {
        match event {
            Event::UnderPointer(asked) => return Some(asked),
            Event::WindowClosed { address } => {
                self.known.remove(&address);
            }
            _ => {}
        }
        None
    }

    fn look(&mut self, hyprland: &Instance, asked: &UnderPointer) -> Found {
        let bus = &self.bus;
        let known = self.known.entry(asked.address).or_insert_with(|| Known {
            finder: None,
            from: Instant::now(),
            alone: LEFT_ALONE,
        });
        if Instant::now() < known.from {
            // One that was slow once is asked again soon.
            return if known.finder.is_some() {
                Found::Nothing
            } else {
                Found::NoTree
            };
        }
        if known.finder.is_none() {
            known.finder = finder(bus, hyprland, asked.address);
        }
        let Some(finder) = &mut known.finder else {
            known.from = Instant::now() + NO_TREE;
            return Found::NoTree;
        };
        // Where things in a popup are is told in the window only by these.
        if asked.popup && !finder.tells_popups(bus) {
            return Found::Nothing;
        }
        match finder.find(bus, asked.at, &asked.drawn) {
            Ok(place) => {
                known.alone = LEFT_ALONE;
                place.map_or(Found::Nothing, Found::Control)
            }
            Err(e) if e.timed_out() => {
                known.from = Instant::now() + known.alone;
                known.alone = (known.alone * 2).min(MOST_ALONE);
                Found::Nothing
            }
            // What was there has gone, or all of its window's tree: that is looked up anew.
            Err(_) => {
                known.finder = None;
                Found::Nothing
            }
        }
    }
}

/// How controls are found in the window `address`, if its program has a tree and the window can be told in it.
fn finder(bus: &A11y, hyprland: &Instance, address: Address) -> Option<Finder> {
    let open = hyprland.windows().ok()?;
    let window = open.iter().find(|w| w.address == address)?;
    let apps = bus.applications().ok()?;
    let app = skyarch_a11y::owner(&apps, u32::try_from(window.pid).ok()?)?;
    let frames = bus.children(&app.root).ok()?;
    let others = open.iter().filter(|w| w.pid == window.pid && w.mapped);
    let frame = which(bus, frames, window, others.count() > 1)?;
    let toolkit = bus.toolkit(&app.root)?;
    let toolkit = match toolkit.to_ascii_lowercase().as_str() {
        "chromium" => Toolkit::Chromium,
        "gtk" => {
            let version = bus.toolkit_version(&app.root)?;
            match version.split('.').next()?.parse::<u32>().ok()? {
                ..4 => Toolkit::Other,
                _ => Toolkit::Gtk4,
            }
        }
        _ => Toolkit::Other,
    };
    Some(Finder::new(frame, toolkit))
}

/// The one of an application's accessible windows that is `window`. With `several` open it has to have its
/// title or its size, alone among them.
fn which(bus: &A11y, frames: Vec<Node>, window: &Window, several: bool) -> Option<Node> {
    if frames.len() == 1 && !several {
        return frames.into_iter().next();
    }
    let seen: Vec<_> = frames
        .into_iter()
        .filter_map(|frame| {
            let info = bus.info(&frame, 0).ok()?;
            let size = info.extents.map_or([0, 0], |e| [e.width, e.height]);
            Some((info.name, size, frame))
        })
        .collect();
    let title = window.title.trim();
    tell(&seen, title, window.size).cloned()
}

fn tell<'a>(seen: &'a [(String, [i32; 2], Node)], title: &str, size: [i32; 2]) -> Option<&'a Node> {
    let alone = |fits: &dyn Fn(&str, [i32; 2]) -> bool| {
        let mut all = seen
            .iter()
            .filter(|(name, size, _)| fits(name.trim(), *size));
        let first = all.next();
        first
            .filter(|_| all.next().is_none())
            .map(|(.., node)| node)
    };
    alone(&|name, _| name == title && !title.is_empty())
        .or_else(|| alone(&|name, s| name == title && s == size))
        .or_else(|| {
            let titled = seen.iter().any(|(name, ..)| name.trim() == title);
            (!titled).then(|| alone(&|_, s| s == size)).flatten()
        })
}

impl Finder {
    fn tells_popups(&self, bus: &A11y) -> bool {
        match self {
            Finder::Rough { .. } => true,
            Finder::Chromium(_) => false,
            Finder::Exact(frame) => bus.toolkit(frame).is_some_and(|toolkit| toolkit == "Qt"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_told_by_what_only_it_has() {
        let node = |i: usize| Node::new(":1.7", &format!("/w/{i}")).unwrap();
        let seen = |all: &[(&str, [i32; 2])]| -> Vec<(String, [i32; 2], Node)> {
            let numbered = all.iter().enumerate();
            numbered
                .map(|(i, (name, size))| ((*name).to_owned(), *size, node(i)))
                .collect()
        };
        let two = seen(&[("Page", [800, 600]), ("Other", [800, 600])]);
        assert_eq!(tell(&two, "Other", [800, 600]), Some(&node(1)));
        assert_eq!(tell(&two, "Renamed since", [800, 600]), None);
        let same = seen(&[("Page", [800, 600]), ("Page", [400, 600])]);
        assert_eq!(tell(&same, "Page", [400, 600]), Some(&node(1)));
        assert_eq!(tell(&same, "Page", [300, 300]), None);
        // The window's title is another one than its tree's.
        assert_eq!(tell(&same, "Page - Files", [400, 600]), Some(&node(1)));
        assert_eq!(tell(&same, "", [1, 1]), None);
    }
}
