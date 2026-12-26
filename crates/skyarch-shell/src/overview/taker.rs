//! The pictures of the windows on the map, asked of the daemon one after the other while the map is open
//! (`ai.skyarch.Overview1`). They come as they are taken, stay in memory, and go with the map.

use std::cell::RefCell;
use std::collections::HashSet;
use std::thread;

use async_channel::{Receiver, Sender};
use skyarch_hypr::Address;
use zbus::blocking::Connection;

use crate::runs::Run;

const OBJECT: (&str, &str) = ("/ai/skyarch/Overview1", "ai.skyarch.Overview1");

/// What a window shows, as packed RGB rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taken {
    pub window: Address,
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl Taken {
    /// None when there is nothing new, or nothing to see.
    fn new(window: Address, (width, height, rgb): (u32, u32, Vec<u8>)) -> Option<Taken> {
        let whole = rgb.len() as u64 == u64::from(width) * u64::from(height) * 3;
        (whole && !rgb.is_empty()).then_some(Taken {
            window,
            width,
            height,
            rgb,
        })
    }
}

/// A window and how large its picture is to be at most, in pixels.
type Wanted = (Address, [u32; 2]);

/// Asks for the pictures from a thread, until it is dropped.
#[derive(Debug)]
pub struct Taker {
    ask: Sender<Wanted>,
    asked: RefCell<HashSet<Address>>,
}

impl Taker {
    /// Tells `taken` of each.
    pub fn start(taken: Sender<Taken>) -> Taker {
        let (ask, wanted) = async_channel::unbounded();
        let take = move || {
            if let Err(e) = take(&wanted, &taken) {
                eprintln!("skyarch-shell: pictures of the windows: {e}");
            }
        };
        if let Err(e) = thread::Builder::new().name("overview".into()).spawn(take) {
            eprintln!("skyarch-shell: pictures of the windows: {e}");
        }
        Taker {
            ask,
            asked: RefCell::default(),
        }
    }

    /// Asks for `window`'s first picture, once.
    pub fn first(&self, window: Address, size: [u32; 2]) {
        if self.asked.borrow_mut().insert(window) {
            let _ = self.ask.try_send((window, size));
        }
    }

    /// Asks for the `windows` as they are by now, unless the last ones asked for are still to come.
    pub fn again(&self, windows: impl IntoIterator<Item = Wanted>) {
        if self.ask.is_empty() {
            for wanted in windows {
                let _ = self.ask.try_send(wanted);
            }
        }
    }
}

impl Drop for Taker {
    fn drop(&mut self) {
        self.ask.close();
    }
}

fn take(wanted: &Receiver<Wanted>, taken: &Sender<Taken>) -> zbus::Result<()> {
    let connection = Connection::session()?;
    let Some((run, _)) = Run::now(&connection) else {
        // Without the daemon there are none: icons and titles do.
        return Ok(());
    };
    let mut said = String::new();
    while let Ok((window, [width, height])) = wanted.recv_blocking() {
        // Closed, it still gives what was asked before.
        if wanted.is_closed() {
            break;
        }
        let asked = &(window.to_string(), width, height);
        let answer = run
            .call_at(&connection, OBJECT, "Picture", asked)
            .and_then(|message| message.body().deserialize::<(u32, u32, Vec<u8>)>());
        match answer.map(|answer| Taken::new(window, answer)) {
            Ok(Some(picture)) => {
                if taken.send_blocking(picture).is_err() {
                    break;
                }
            }
            Ok(None) => {}
            // One that has closed meanwhile, say.
            Err(e) => {
                let e = e.to_string();
                if e != said {
                    eprintln!("skyarch-shell: a picture of a window: {e}");
                    said = e;
                }
            }
        }
    }
    run.call_at(&connection, OBJECT, "Close", &()).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_picture_is_one() {
        let window = Address(0x10);
        assert!(Taken::new(window, (2, 1, vec![0; 6])).is_some());
        assert_eq!(Taken::new(window, (2, 1, vec![0; 5])), None);
        assert_eq!(Taken::new(window, (0, 0, Vec::new())), None);
    }

    #[test]
    fn each_window_is_asked_for_once_and_again_when_the_rest_is_done() {
        let (ask, wanted) = async_channel::unbounded();
        let taker = Taker {
            ask,
            asked: RefCell::default(),
        };
        let size = [4, 3];
        taker.first(Address(1), size);
        taker.first(Address(1), size);
        taker.again([(Address(2), size)]);
        assert_eq!(wanted.try_recv(), Ok((Address(1), size)));
        assert!(wanted.is_empty(), "not while one is to come");
        taker.again([(Address(2), size)]);
        assert_eq!(wanted.try_recv(), Ok((Address(2), size)));
        drop(taker);
        assert!(wanted.is_closed());
    }
}
