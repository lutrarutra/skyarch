//! Turning skills on and off, which skyarch's daemon does for the settings and the shell (`ai.skyarch.Skills1`). What
//! skills there are is in their files (skyarch-skills).

use zbus::blocking::Connection;

use crate::Error;
use crate::agents::{SERVICE, refused};
use crate::bus::{proxy, unhurried};

const PATH: &str = "/ai/skyarch/Skills1";
const INTERFACE: &str = "ai.skyarch.Skills1";

/// Turns the skill `id` on or off. One with tools is first asked about on a card: until the person answers it, this
/// waits.
pub fn turn(id: &str, on: bool) -> Result<(), Error> {
    let bus = Connection::session()?;
    proxy(&bus, SERVICE, PATH, INTERFACE)
        .and_then(|skills| unhurried(&skills, "Turn", &(id, on)))
        .map_err(refused)
}

/// What the system agent is told, whichever program it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instructions {
    pub text: String,
    /// skyarch's own text, as it is now.
    pub original: String,
    /// skyarch's own as it was when the person wrote theirs. None: they have none.
    pub from: Option<String>,
}

pub fn instructions() -> Result<Instructions, Error> {
    let bus = Connection::session()?;
    let (text, original, from): (String, String, String) =
        proxy(&bus, SERVICE, PATH, INTERFACE)?.call("Instructions", &())?;
    Ok(Instructions {
        text,
        original,
        from: Some(from).filter(|from| !from.is_empty()),
    })
}

/// Has the system agent be told `text` from its next request on. An empty one is skyarch's own again.
pub fn set_instructions(text: &str) -> Result<(), Error> {
    let bus = Connection::session()?;
    let skills = proxy(&bus, SERVICE, PATH, INTERFACE)?;
    let done: zbus::Result<()> = skills.call("SetInstructions", &text);
    done.map_err(refused)
}
