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
