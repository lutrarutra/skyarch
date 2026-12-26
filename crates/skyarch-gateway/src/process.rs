//! Whose a connection is, and that nobody looks into this process.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::net::{SocketAddr, TcpStream};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::process::{DumpableBehavior, Resource, Rlimit, set_dumpable_behavior, setrlimit};

/// Keeps this process's memory, which has the keys, out of core dumps and from the user's other programs.
pub fn keep_private() -> io::Result<()> {
    set_dumpable_behavior(DumpableBehavior::NotDumpable)?;
    let none = Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    Ok(setrlimit(Resource::Core, none)?)
}

/// Whether the other end of `client` is a socket of the process `pid` or of one that descends from it.
pub fn is_of(client: &TcpStream, pid: u32) -> bool {
    let Ok(SocketAddr::V4(from)) = client.peer_addr() else {
        return false;
    };
    let Ok(SocketAddr::V4(to)) = client.local_addr() else {
        return false;
    };
    // As the kernel writes them: the address in the processor's order.
    let as_listed = |at: &std::net::SocketAddrV4| {
        let ip = u32::from_ne_bytes(at.ip().octets());
        format!("{ip:08X}:{:04X}", at.port())
    };
    let Ok(sockets) = fs::read_to_string("/proc/net/tcp") else {
        return false;
    };
    let Some(inode) = inode(&sockets, &as_listed(&from), &as_listed(&to)) else {
        return false;
    };
    let wanted = format!("socket:[{inode}]");
    family(pid).into_iter().any(|pid| {
        let open = fs::read_dir(format!("/proc/{pid}/fd"));
        open.into_iter()
            .flatten()
            .flatten()
            .filter_map(|file| fs::read_link(file.path()).ok())
            .any(|file| file.as_os_str() == wanted.as_str())
    })
}

/// The inode of the socket from `from` to `to` in `/proc/net/tcp`.
fn inode<'a>(sockets: &'a str, from: &str, to: &str) -> Option<&'a str> {
    sockets.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let is_it = parts.nth(1) == Some(from) && parts.next() == Some(to);
        // The state, queues, timer, retries, user and timeout lie between.
        is_it.then(|| parts.nth(6)).flatten()
    })
}

/// `pid` and all that descend from it now.
fn family(pid: u32) -> HashSet<u32> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(child) = name.to_str().and_then(|name| name.parse().ok()) else {
            continue;
        };
        let parent = fs::read_to_string(entry.path().join("stat"))
            .ok()
            .and_then(|stat| {
                // Its name, in parentheses, may have anything in it.
                let (_, after) = stat.rsplit_once(')')?;
                after.split_whitespace().nth(1)?.parse().ok()
            });
        if let Some(parent) = parent {
            children.entry(parent).or_default().push(child);
        }
    }
    let mut family = HashSet::new();
    let mut next = vec![pid];
    while let Some(one) = next.pop() {
        if family.insert(one) {
            next.extend(children.remove(&one).unwrap_or_default());
        }
    }
    family
}

/// Whether the other end of `client` closed the connection.
pub fn has_left(client: &TcpStream) -> bool {
    left_within(client, 0)
}

/// The same, waiting for it for at most `millis`.
pub fn left_within(client: &TcpStream, millis: u32) -> bool {
    let left = PollFlags::RDHUP | PollFlags::HUP | PollFlags::ERR;
    let mut watched = [PollFd::new(client, PollFlags::RDHUP)];
    let limit = Timespec {
        tv_sec: i64::from(millis / 1000),
        tv_nsec: i64::from(millis % 1000) * 1_000_000,
    };
    matches!(poll(&mut watched, Some(&limit)), Ok(1..)) && watched[0].revents().intersects(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_socket_is_found_by_both_its_ends() {
        let sockets = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   \
            0: 0100007F:1F90 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 111 1 0 20 4 30 10 -1\n   \
            1: 0100007F:9C40 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 222 1 0 20 4 30 10 -1\n";
        assert_eq!(
            inode(sockets, "0100007F:9C40", "0100007F:1F90"),
            Some("222")
        );
        assert_eq!(inode(sockets, "0100007F:9C40", "0100007F:0050"), None);
    }

    #[test]
    fn a_family_is_a_process_and_what_it_started() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let me = std::process::id();
        assert!(family(me).contains(&child.id()));
        assert_eq!(family(child.id()), HashSet::from([child.id()]));
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
