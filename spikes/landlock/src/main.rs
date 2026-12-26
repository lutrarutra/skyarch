//! Does Landlock confine a process the way skill tools need? Run: landlock-spike <allowed dir>
use landlock::{
    path_beneath_rules, Access, AccessFs, AccessNet, NetPort, Ruleset, RulesetAttr,
    RulesetCreatedAttr, Scope, ABI,
};
use std::io::Write;
use std::net::{TcpStream, UdpSocket};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::process::Command;
use std::time::Duration;

fn report(what: &str, result: std::io::Result<impl std::fmt::Debug>) {
    match result {
        Ok(_) => println!("ALLOWED  {what}"),
        Err(e) => println!("denied   {what}: {e}"),
    }
}

fn main() {
    let allowed = std::env::args().nth(1).expect("an allowed directory");
    let open_port: Option<u16> = std::env::args().nth(2).map(|p| p.parse().unwrap());
    let home = std::env::var("HOME").unwrap();
    let bus = format!("/run/user/{}/bus", unsafe { libc::getuid() });

    // Before: an abstract socket made outside the sandbox, and a check that it all works now.
    let name = SocketAddr::from_abstract_name(b"skyarch-spike").unwrap();
    let _listener = UnixListener::bind_addr(&name).unwrap();
    println!("-- before");
    report("read /etc/hostname", std::fs::read("/etc/hostname"));
    report("connect session bus", UnixStream::connect(&bus));

    let abi = ABI::V10;
    let mut ruleset = Ruleset::default()
        .handle_access(AccessFs::from_all(abi)).unwrap()
        .handle_access(AccessNet::from_all(abi)).unwrap()
        .scope(Scope::from_all(abi)).unwrap()
        .create().unwrap()
        .add_rules(path_beneath_rules(["/usr", "/etc/ld.so.cache"], AccessFs::from_read(abi))).unwrap()
        .add_rules(path_beneath_rules([&allowed], AccessFs::from_read(abi) & !AccessFs::Execute)).unwrap();
    if let Some(port) = open_port {
        ruleset = ruleset
            .add_rule(NetPort::new(port, AccessNet::ConnectTcp)).unwrap()
            // DNS: an ephemeral bind and a datagram to port 53, plus resolv.conf.
            .add_rule(NetPort::new(0, AccessNet::BindUdp)).unwrap()
            .add_rule(NetPort::new(53, AccessNet::ConnectSendUdp)).unwrap()
            .add_rules(path_beneath_rules(["/etc/resolv.conf", "/etc/hosts", "/etc/nsswitch.conf"], AccessFs::from_read(abi))).unwrap();
    }
    let status = ruleset.restrict_self().unwrap();
    println!("-- after: {:?}, no_new_privs {}", status.ruleset, status.no_new_privs);

    report(&format!("read {allowed}/SKILL.md"), std::fs::read(format!("{allowed}/SKILL.md")));
    report(&format!("write {allowed}/out"), std::fs::File::create(format!("{allowed}/out")).and_then(|mut f| f.write_all(b"x")));
    report("read /etc/hostname", std::fs::read("/etc/hostname"));
    report("read ~/.bashrc", std::fs::read(format!("{home}/.bashrc")));
    report("list ~", std::fs::read_dir(&home).map(|d| d.count()));
    report("write /tmp/spike", std::fs::write("/tmp/spike", b"x"));
    let t = Duration::from_secs(3);
    report("tcp 1.1.1.1:443", TcpStream::connect_timeout(&"1.1.1.1:443".parse().unwrap(), t));
    report("tcp 1.1.1.1:80", TcpStream::connect_timeout(&"1.1.1.1:80".parse().unwrap(), t));
    report("tcp 127.0.0.1:8080", TcpStream::connect_timeout(&"127.0.0.1:8080".parse().unwrap(), t));
    report("udp 1.1.1.1:53", UdpSocket::bind("0.0.0.0:0").and_then(|s| s.send_to(b"x", "1.1.1.1:53")));
    report("udp 1.1.1.1:123", UdpSocket::bind("0.0.0.0:0").and_then(|s| s.send_to(b"x", "1.1.1.1:123")));
    report("tcp listen :7777", std::net::TcpListener::bind("127.0.0.1:7777"));
    report("connect session bus", UnixStream::connect(&bus));
    report("connect abstract socket", UnixStream::connect_addr(&name));
    report("signal parent", {
        let r = unsafe { libc::kill(libc::getppid(), 0) };
        if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
    });
    report("run /usr/bin/true", Command::new("/usr/bin/true").status());
    report("child cat /etc/hostname", Command::new("/usr/bin/cat").arg("/etc/hostname").output()
        .and_then(|o| if o.status.success() { Ok(()) } else { Err(std::io::Error::other(String::from_utf8_lossy(&o.stderr).trim().to_string())) }));
    report("run a file from the allowed dir", Command::new(format!("{allowed}/tool")).status());
}
