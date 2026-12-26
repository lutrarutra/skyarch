//! Times since the machine started, which two processes can compare.

use std::fs;
use std::io;
use std::time::Duration;

/// `/proc` counts in hundredths of a second (`USER_HZ`), whatever the kernel's own tick.
const TICK: u64 = 10;

/// Now.
pub fn now() -> io::Result<Duration> {
    let uptime = fs::read_to_string("/proc/uptime")?;
    parse_uptime(&uptime).ok_or_else(|| io::Error::other("/proc/uptime isn't as expected"))
}

/// When this process was started.
pub fn started() -> io::Result<Duration> {
    let stat = fs::read_to_string("/proc/self/stat")?;
    parse_started(&stat).ok_or_else(|| io::Error::other("/proc/self/stat isn't as expected"))
}

fn parse_uptime(uptime: &str) -> Option<Duration> {
    let seconds: f64 = uptime.split_whitespace().next()?.parse().ok()?;
    Duration::try_from_secs_f64(seconds).ok()
}

/// The 22nd field; the second, the program's name in brackets, may hold spaces.
fn parse_started(stat: &str) -> Option<Duration> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let ticks: u64 = rest.split_whitespace().nth(19)?.parse().ok()?;
    Some(Duration::from_millis(ticks * TICK))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_from_proc() {
        let up = Some(Duration::from_millis(350_735_470));
        let read = parse_uptime("350735.47 234388.90\n").unwrap();
        assert_eq!(read.as_millis(), 350_735_470);
        let stat = "4242 (a (b) c) S 1 4242 4242 0 -1 4194560 900 0 0 0 1 2 0 0 20 0 5 0 \
                    35073547 1000000 2000 18446744073709551615";
        assert_eq!(parse_started(stat), up);
        // This process started before now, and not long ago.
        let age = now().unwrap().checked_sub(started().unwrap()).unwrap();
        assert!(age < Duration::from_secs(3600));
    }
}
