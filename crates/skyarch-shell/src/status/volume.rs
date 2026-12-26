//! The wheel over the sound's icon: turns the volume, and tells the sound server the latest and never two
//! at once.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{gio, glib};
use skyarch_system::sound::{Device, Server, Sound};

/// For a step of the wheel, in percent.
const STEP: f64 = 5.0;
/// How long what was asked for counts more than what the server says: its word comes a moment later.
const LATE: Duration = Duration::from_millis(700);

#[derive(Debug)]
pub struct Volume {
    server: Server,
    output: RefCell<Option<Device>>,
    aim: Cell<Option<(f64, Instant)>>,
    next: Cell<Option<u32>>,
    busy: Cell<bool>,
}

impl Volume {
    pub fn new(server: Server) -> Rc<Volume> {
        Rc::new(Volume {
            server,
            output: RefCell::default(),
            aim: Cell::new(None),
            next: Cell::new(None),
            busy: Cell::new(false),
        })
    }

    /// What there is now.
    pub fn follow(&self, now: Option<&Sound>) {
        let output = now.and_then(|sound| {
            let default = sound.outputs.iter().find(|one| one.default);
            default.or(sound.outputs.first()).cloned()
        });
        let mut before = self.output.borrow_mut();
        *before = output.map(|mut output| {
            if let Some(before) = &*before {
                output.keep_balance(before);
            }
            output
        });
    }

    /// Turns it by `steps`: more than 0 is up.
    pub fn turn(self: &Rc<Self>, steps: f64) {
        let Some(percent) = self.output.borrow().as_ref().map(|one| one.percent) else {
            return;
        };
        let aim = self.aim.get().filter(|(_, at)| at.elapsed() < LATE);
        let from = aim.map_or(f64::from(percent), |(aim, _)| aim);
        let to = turned(from, steps);
        self.aim.set(Some((to, Instant::now())));
        self.next.set(Some(to.round() as u32));
        self.tell();
    }

    fn tell(self: &Rc<Self>) {
        if self.busy.replace(true) {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            while let Some(to) = this.next.take() {
                let Some(output) = this.output.borrow().clone() else {
                    break;
                };
                let server = this.server.clone();
                let told = gio::spawn_blocking(move || {
                    server.set_volume(&output, to)?;
                    // Whoever turns it up wants to hear it.
                    match output.muted && to > output.percent {
                        true => server.set_muted(&output, false),
                        false => Ok(()),
                    }
                });
                if let Ok(Err(error)) = told.await {
                    eprintln!("skyarch-shell: the volume: {error}");
                    break;
                }
            }
            this.busy.set(false);
        });
    }
}

/// Never above full level; from above it only down.
fn turned(from: f64, steps: f64) -> f64 {
    let to = from + steps * STEP;
    match steps > 0.0 {
        true => to.min(100.0).max(from.min(100.0)),
        false => to.clamp(0.0, 100.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wheel_stays_between_silence_and_full() {
        assert_eq!(turned(40.0, 1.0), 45.0);
        assert_eq!(turned(98.0, 1.0), 100.0);
        assert_eq!(turned(3.0, -1.0), 0.0);
        // Amplified by another program: down from there, and never further up.
        assert_eq!(turned(140.0, -1.0), 100.0);
        assert_eq!(turned(140.0, 1.0), 100.0);
        // A touchpad's small steps add up.
        assert_eq!(turned(turned(50.0, 0.1), 0.1), 51.0);
    }
}
