//! Words for the journal: what a greeter writes to its standard error is drawn over the login on the console.

use std::os::unix::net::UnixDatagram;

const SOCKET: &str = "/run/systemd/journal/socket";

/// Writes a line to the journal, `journalctl -t skyarch-login`; to the standard error where there is none.
pub fn say(words: &str) {
    let words = words.replace('\n', " ");
    let entry = format!("SYSLOG_IDENTIFIER=skyarch-login\nPRIORITY=4\nMESSAGE={words}\n");
    let sent = UnixDatagram::unbound().and_then(|out| out.send_to(entry.as_bytes(), SOCKET));
    if sent.is_err() {
        eprintln!("skyarch-login: {words}");
    }
}
