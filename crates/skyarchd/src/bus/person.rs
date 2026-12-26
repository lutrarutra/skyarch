//! What only the person decides: which services the agents may use, with which key and at whose cost. The
//! settings, the shell and the person's own terminal ask for it over the bus; what the agent started may not. Like all
//! programs of one user it could reach the bus, so the daemon looks at whose child it is.
//!
//! An app that the agent opened isn't told from one of the person's: the compositor starts both. So what lets
//! an agent spend money or reach a service ([`decides`]) is taken from skyarch's own windows alone, as the
//! answers to cards are: from the shell that the user's systemd runs, and the settings beside the daemon.
//!
//! **What this doesn't stop:** the settings are known by the program that `/proc` names, as nothing starts them as
//! a unit. A program that the compositor started can become that program and have a library of its own in it
//! (`LD_PRELOAD`), or stop it and write into its memory. Such a program needs the person's yes to be written and
//! started, and can already ask the keyring itself, which answers every program of the user's.

use zbus::fdo;
use zbus::message::Header;

use super::desktop::{SETTINGS, installed};
use crate::audit::Peer;
use crate::{commands, processes};

/// Why it isn't done.
const NOT_THEIRS: &str = "only the person changes this, in the settings";

/// An error unless `header` is of a call that nothing the agent started made: a command, a harness, a maker's script.
pub(super) async fn asks(
    header: &Header<'_>,
    connection: &zbus::Connection,
) -> Result<(), fdo::Error> {
    let peer = super::peer(header, connection).await?;
    started_by_the_person(&peer)
}

fn started_by_the_person(peer: &Peer) -> Result<(), fdo::Error> {
    let daemon = i64::from(std::process::id());
    match commands::is_a_commands(peer.pid) || processes::descends(i64::from(peer.pid), daemon) {
        true => Err(fdo::Error::AccessDenied(NOT_THEIRS.into())),
        false => Ok(()),
    }
}

/// An error unless `header` is of a call of the shell's or the settings': for which service an agent may ask, with
/// which key, and which model.
pub(super) async fn decides(
    header: &Header<'_>,
    connection: &zbus::Connection,
) -> Result<(), fdo::Error> {
    let peer = super::peer(header, connection).await?;
    started_by_the_person(&peer)?;
    // In a test, that is the test itself.
    if is_settings(&peer) || (cfg!(test) && peer.pid == std::process::id()) {
        return Ok(());
    }
    match super::pictures::is_shell(peer.pid, connection).await {
        Ok(true) => Ok(()),
        _ => Err(fdo::Error::AccessDenied(NOT_THEIRS.into())),
    }
}

/// An error unless `header` is of a call of the running shell's: for what the person switches on there, each time anew.
pub(super) async fn in_the_shell(
    header: &Header<'_>,
    connection: &zbus::Connection,
) -> Result<(), fdo::Error> {
    let peer = super::peer(header, connection).await?;
    started_by_the_person(&peer)?;
    match super::pictures::is_shell(peer.pid, connection).await {
        Ok(true) => Ok(()),
        _ => Err(fdo::Error::AccessDenied(
            "only the running shell starts an agent with the desktop".into(),
        )),
    }
}

/// The process that `header` is of, if it is `skyarch`, the program beside the daemon, and nothing that an agent started.
pub(super) async fn of_skyarch(
    header: &Header<'_>,
    connection: &zbus::Connection,
) -> Result<u32, fdo::Error> {
    let peer = super::peer(header, connection).await?;
    started_by_the_person(&peer)?;
    match is_beside(&peer, "skyarch") {
        true => Ok(peer.pid),
        false => Err(fdo::Error::AccessDenied(
            "only skyarch's own program takes this".into(),
        )),
    }
}

/// Whether `peer` is the settings' program, the one beside the daemon.
fn is_settings(peer: &Peer) -> bool {
    is_beside(peer, SETTINGS)
}

/// Whether `peer` is the program `name` beside the daemon.
fn is_beside(peer: &Peer, name: &str) -> bool {
    let program = std::env::current_exe().map(|own| installed(&own).with_file_name(name));
    program.is_ok_and(|program| {
        peer.exe
            .as_deref()
            .is_some_and(|exe| installed(exe) == program)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_are_the_program_beside_the_daemon() {
        let own = std::env::current_exe().unwrap();
        let is = |exe: std::path::PathBuf| {
            is_settings(&Peer {
                pid: 1,
                exe: Some(exe),
            })
        };
        assert!(is(own.with_file_name(SETTINGS)));
        assert!(is(own.with_file_name(format!("{SETTINGS} (deleted)"))));
        assert!(!is("/tmp/skyarch-settings".into()));
        assert!(!is_settings(&Peer { pid: 1, exe: None }));
    }
}
