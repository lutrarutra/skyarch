//! The night light: the screens' light is warm when the person wants it, always or from sunset to
//! sunrise. Where the sun is comes from the time zone's city, as the wallpaper's sky does: no
//! location service is asked. Hyprland does the colouring ([`Tint`]) for as long as the daemon
//! holds it, so with the daemon gone the screens are as they were. A display that can't change its
//! colours is said to be one ([`tintable`]), whether the light is on or not.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime};

use skyarch_sky::Place;
use skyarch_system::desktop::{self, WARMTH, When};
use skyarch_wayland::{Tint, tintable, warmth};

use crate::desktop::Error;
use crate::displays::Displays;
use crate::saved::Saved;

/// How warm the light is unless chosen otherwise, in Kelvin.
const WARM: u32 = 4000;
/// How often it's looked where the sun is.
const LOOK: Duration = Duration::from_secs(60);
/// The sun's height when its upper edge sets, through the air, in degrees.
const SUNSET: f64 = -0.83;

/// The night light. Dropped by all, it ends.
#[derive(Debug, Clone)]
pub struct Night {
    now: Arc<Mutex<desktop::Night>>,
    again: Sender<()>,
}

impl Night {
    /// As it was kept, telling `displays`' listener when it changes by itself.
    pub fn start(displays: Arc<Displays>) -> Night {
        let (when, warmth) = Saved::load().night.unwrap_or((When::Off, WARM));
        let (again, told) = mpsc::channel();
        let night = Night {
            now: Arc::new(Mutex::new(desktop::Night {
                when,
                warmth,
                ..desktop::Night::default()
            })),
            again,
        };
        let now = night.now.clone();
        let started = thread::Builder::new().name("night".into()).spawn(move || {
            let mut tint = None;
            let mut screens = Screens::new();
            let mut again = true;
            loop {
                // One that was just plugged in may take a moment until it can be told.
                if again || screens.is_empty() || screens.values().any(Option::is_none) {
                    screens = tintable().unwrap_or_default();
                }
                if light(&now, &mut tint, &screens) {
                    displays.changed("night");
                }
                again = match told.recv_timeout(LOOK) {
                    Ok(()) => true,
                    Err(RecvTimeoutError::Timeout) => false,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
            }
        });
        if let Err(e) = started {
            night.lock().problem = format!("The night light didn't start: {e}.");
        }
        night
    }

    fn lock(&self) -> MutexGuard<'_, desktop::Night> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn read(&self) -> desktop::Night {
        self.lock().clone()
    }

    /// Changes it, and keeps that.
    pub fn set(&self, when: When, warmth: u32) -> Result<(), Error> {
        if !WARMTH.contains(&warmth) {
            return Err("The night light has no such warmth".into());
        }
        {
            let mut now = self.lock();
            (now.when, now.warmth) = (when, warmth);
        }
        self.look();
        Saved::change(|saved| saved.night = Some((when, warmth)))
    }

    /// Looks again now: a display came, which is as it was made.
    pub fn look(&self) {
        let _ = self.again.send(());
    }
}

/// The displays, and whether each can change its colours, where that is known.
type Screens = BTreeMap<String, Option<bool>>;

/// Which of `screens` can't change their colours, as a sentence, and whether that is all of them;
/// None when none is known to be such.
fn cant(screens: &Screens) -> Option<(String, bool)> {
    let known: Vec<&str> = screens
        .iter()
        .filter(|(_, can)| **can == Some(false))
        .map(|(name, _)| name.as_str())
        .collect();
    let all = known.len() == screens.len();
    let who = match &known[..] {
        [] => return None,
        [_] if all => "This display",
        _ if all => "None of these displays",
        [one] => one,
        [several @ .., last] => &format!("{} and {last}", several.join(", ")),
    };
    let does = match (all, known.len()) {
        (true, 1) => "can't change its colours, so the night light does nothing here.",
        (true, _) => "can change its colours, so the night light does nothing here.",
        (false, 1) => "can't change its colours: the night light does nothing there.",
        (false, _) => "can't change their colours: the night light does nothing there.",
    };
    Some((format!("{who} {does}"), all))
}

/// Makes the light as it should be; whether that is news.
fn light(night: &Mutex<desktop::Night>, tint: &mut Option<Tint>, screens: &Screens) -> bool {
    let lock = || night.lock().unwrap_or_else(PoisonError::into_inner);
    let (when, kelvin) = {
        let now = lock();
        (now.when, now.warmth)
    };
    let place = Place::from_timezone();
    let warm = match when {
        When::Off => false,
        When::On => true,
        When::Night => place
            .as_ref()
            .is_some_and(|place| dark(SystemTime::now(), place)),
    };
    let cant = cant(screens);
    let nowhere = cant.as_ref().is_some_and(|(_, all)| *all);
    let warm = warm && !nowhere;
    let problem = if warm {
        colour(tint, kelvin).err()
    } else {
        // The colours are Hyprland's own again.
        *tint = None;
        None
    };
    let mut now = lock();
    let before = now.clone();
    now.place = place.map(|place| place.name);
    now.warm = warm && problem.is_none();
    now.problem = match (problem, cant) {
        (Some(e), _) => format!("The colour of the screens can't be changed: {e}."),
        (None, Some((why, _))) => why,
        (None, None) => String::new(),
    };
    *now != before
}

/// Colours every screen, over the connection there is or a new one.
fn colour(tint: &mut Option<Tint>, kelvin: u32) -> skyarch_wayland::Result<()> {
    let mut held = match tint.take() {
        Some(held) => held,
        None => Tint::connect()?,
    };
    held.set(warmth(kelvin))?;
    *tint = Some(held);
    Ok(())
}

/// Whether the sun is down at `place`.
fn dark(time: SystemTime, place: &Place) -> bool {
    let jd = skyarch_sky::julian_day(time);
    let (ra, dec) = skyarch_sky::sun(jd);
    skyarch_sky::horizontal(ra, dec, jd, place).altitude < SUNSET
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use super::*;

    #[test]
    fn displays_that_cant_change_their_colours_are_named() {
        let screens = |all: &[(&str, Option<bool>)]| -> Screens {
            all.iter()
                .map(|(name, can)| ((*name).to_owned(), *can))
                .collect()
        };
        let said = |all: &[(&str, Option<bool>)]| cant(&screens(all));
        let (yes, no) = (Some(true), Some(false));
        // Not known isn't no.
        for fine in [&[][..], &[("DP-1", yes)], &[("DP-1", None), ("DP-2", yes)]] {
            assert_eq!(said(fine), None);
        }
        let (one, all) = said(&[("Virtual-1", no)]).unwrap();
        assert!(all && one.starts_with("This display can't change its colours"));
        let (both, all) = said(&[("Virtual-1", no), ("Virtual-2", no)]).unwrap();
        assert!(all && both.starts_with("None of these displays can change its colours"));
        let (some, all) = said(&[("DP-1", yes), ("DP-2", no)]).unwrap();
        assert!(!all && some.starts_with("DP-2 can't change its colours: "));
        let (some, all) = said(&[("DP-1", no), ("DP-2", no), ("eDP-1", None)]).unwrap();
        assert!(!all && some.starts_with("DP-1 and DP-2 can't change their colours: "));
    }

    #[test]
    fn a_light_that_does_nothing_isnt_said_to_be_on() {
        let night = Mutex::new(desktop::Night {
            when: When::On,
            warmth: WARM,
            ..desktop::Night::default()
        });
        // Hyprland isn't asked, or this would say that there is none.
        let screens = Screens::from([("Virtual-1".to_owned(), Some(false))]);
        let mut tint = None;
        assert!(light(&night, &mut tint, &screens));
        let now = night.lock().unwrap().clone();
        assert!(!now.warm && tint.is_none());
        assert!(
            now.problem.starts_with("This display can't"),
            "{}",
            now.problem
        );
    }

    #[test]
    fn the_sun_sets_when_it_does() {
        // London, 2026-06-21: sunrise 03:43 and sunset 20:22 UTC, to a few minutes.
        let london = Place::new("London", 51.51, -0.13);
        let at = |hour: u64, minute: u64| {
            let midnight = 1_782_000_000;
            let time = UNIX_EPOCH + Duration::from_secs(midnight + hour * 3600 + minute * 60);
            dark(time, &london)
        };
        assert!(at(3, 33));
        assert!(!at(3, 53));
        assert!(!at(12, 0));
        assert!(!at(20, 12));
        assert!(at(20, 32));
    }
}
