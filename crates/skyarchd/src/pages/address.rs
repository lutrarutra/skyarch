//! Which web addresses the agents' page reader goes to: what an address may look like, and which
//! computers it may name.
//!
//! The daemon runs inside the user's own network, where a router's settings page or a program's
//! port asks nobody for a password. So a page is only fetched from an address of the public
//! internet, and that is looked at after the name was looked up, on the very addresses that are
//! connected to ([`Checked`]): what a name says, or said a moment ago, proves nothing.

use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::NextTimeout;

/// The longest address an agent may name, in characters, and its parts: enough for the pages people
/// link to, and little for what a tricked agent might carry out in one.
pub const LONGEST: usize = 600;
const LONGEST_PATH: usize = 300;
const LONGEST_QUERY: usize = 200;
const LONGEST_HOST: usize = 80;
const LONGEST_LABEL: usize = 40;
const LABELS: usize = 6;
/// The longest run of letters and digits without a break: a commit's or a document's ID fits, a text
/// written as base64 or hexadecimal hardly.
const LONGEST_RUN: usize = 64;
/// The longest address a site may lead on to.
const LONGEST_LED: usize = 2000;

/// Names that mean this computer or its own network, whatever they are looked up as.
const LOCAL_ENDS: [&str; 11] = [
    "localhost",
    "local",
    "localdomain",
    "internal",
    "intranet",
    "private",
    "corp",
    "home",
    "lan",
    "arpa",
    "onion",
];

/// The address an agent named: one that may be fetched ([`checked`]), and short enough not to carry
/// much out ([`LONGEST`]). The error says what is wrong, for the agent.
pub fn asked(address: &str, plain: bool) -> Result<Uri, String> {
    let address = address.trim();
    // As a person writes it, without a scheme.
    let address = match address.contains("://") {
        true => address.to_owned(),
        false => format!("https://{address}"),
    };
    let too_long = |what: &str, most: usize| {
        Err(format!(
            "its {what} is longer than the {most} characters read_page takes. Take the page's plain \
             address, and never put what you know of the user in one"
        ))
    };
    if address.chars().count() > LONGEST {
        return too_long("address", LONGEST);
    }
    let uri = checked(&address, plain)?;
    let host = uri.host().unwrap_or_default();
    // As they read: a title in another script is written three times as long, or nine.
    let (path, query) = (
        decoded(uri.path()),
        decoded(uri.query().unwrap_or_default()),
    );
    if host.len() > LONGEST_HOST
        || host.split('.').count() > LABELS
        || host.split('.').any(|label| label.len() > LONGEST_LABEL)
    {
        return Err("its host name is too long or has too many parts".into());
    }
    if path.chars().count() > LONGEST_PATH {
        return too_long("path", LONGEST_PATH);
    }
    if query.chars().count() > LONGEST_QUERY {
        return too_long("part after the ?", LONGEST_QUERY);
    }
    let breaks = |c: char| !(c.is_ascii_alphanumeric() || "=+".contains(c));
    let mut runs = path.split(breaks).chain(query.split(breaks));
    if runs.any(|run| run.len() > LONGEST_RUN) {
        return Err("it has a long run of letters and digits, as something encoded has".into());
    }
    Ok(uri)
}

/// `address` as one that may be fetched: https (an `http://` one is asked for with https, never
/// without), a host with a public-looking name, no name or password in it, and no port of its own.
/// `plain` is for tests, whose sites are on this computer and speak http.
pub fn checked(address: &str, plain: bool) -> Result<Uri, String> {
    const NONE: &str = "it isn't a web address";
    if address.len() > LONGEST_LED {
        return Err("the address is too long".into());
    }
    let address = encoded(address);
    if !address
        .chars()
        .all(|c| c.is_ascii_graphic() && !"\"'`\\<>{}|^".contains(c))
    {
        return Err(NONE.into());
    }
    let (scheme, rest) = address.split_once("://").ok_or(NONE)?;
    let address = match scheme.to_ascii_lowercase().as_str() {
        "http" if plain => address.clone(),
        "http" | "https" => format!("https://{rest}"),
        _ => return Err("only web addresses (https://…) are read".into()),
    };
    let uri: Uri = address.parse().map_err(|_| NONE)?;
    let (Some(host), Some(authority)) = (uri.host(), uri.authority()) else {
        return Err(NONE.into());
    };
    if authority.as_str().contains('@') {
        return Err("an address with a name or password in it isn't taken".into());
    }
    named(host)?;
    if !plain && authority.as_str().len() != host.len() && uri.port_u16() != Some(443) {
        return Err("an address with a port of its own isn't taken".into());
    }
    Ok(uri)
}

/// Whether `host` is a name as public sites have one: with a dot, and no number, whichever way that
/// is written.
fn named(host: &str) -> Result<(), String> {
    let fits = |label: &str| {
        !label.is_empty()
            && label.len() <= 63
            && label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
    };
    let host = host.to_ascii_lowercase();
    let end = host.rsplit('.').next().unwrap_or_default();
    // `127.1`, `0x7f.0x1` and `2130706433` are numbers to the system.
    let is_end = end.starts_with("xn--") || end.chars().all(|c| c.is_ascii_alphabetic());
    if !host.contains('.') || !host.split('.').all(fits) || !is_end || end.len() < 2 {
        return Err("only sites with a name, such as example.com, are read".into());
    }
    if LOCAL_ENDS.contains(&end) {
        return Err("that name is of this computer or its own network, which isn't read".into());
    }
    Ok(())
}

/// `address` with what isn't ASCII written as an address has it: agents copy them as they are shown.
/// Not in the host, whose letters could pass for others.
fn encoded(address: &str) -> String {
    let mut out = String::with_capacity(address.len());
    for c in address.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut bytes = [0; 4];
            for byte in c.encode_utf8(&mut bytes).bytes() {
                out += &format!("%{byte:02X}");
            }
        }
    }
    out
}

/// `text` with its `%xx` as the characters they are.
pub fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |i: usize| char::from(*bytes.get(i)?).to_digit(16);
        match (bytes[at], hex(at + 1), hex(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            (byte, ..) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Where `link`, on the page at `from`, leads; None when that is no web page, or the same one.
pub fn joined(from: &Uri, link: &str) -> Option<String> {
    let link = link.trim();
    let link = link.split('#').next().unwrap_or_default();
    let scheme = from.scheme_str().unwrap_or("https");
    let authority = from.authority()?.as_str();
    let named = link
        .find([':', '/', '?'])
        .filter(|at| link[*at..].starts_with(':'));
    if let Some(at) = named {
        let scheme = link[..at].to_ascii_lowercase();
        let web = matches!(scheme.as_str(), "http" | "https") && link[at..].starts_with("://");
        return web.then(|| link.to_owned());
    }
    if link.is_empty() {
        return None;
    }
    if link.starts_with("//") {
        return Some(format!("{scheme}:{link}"));
    }
    if link.starts_with('?') {
        return Some(format!("{scheme}://{authority}{}{link}", from.path()));
    }
    let (path, query) = match link.find('?') {
        Some(at) => link.split_at(at),
        None => (link, ""),
    };
    let folder = match path.starts_with('/') {
        true => "",
        false => from
            .path()
            .rsplit_once('/')
            .map_or("", |(folder, _)| folder),
    };
    let whole = format!("{folder}/{}", path.strip_prefix('/').unwrap_or(path));
    let mut parts: Vec<&str> = Vec::new();
    let last = whole.split('/').count() - 1;
    for (at, part) in whole.split('/').enumerate().skip(1) {
        match part {
            "." | ".." => {
                if part == ".." {
                    parts.pop();
                }
                if at == last {
                    parts.push("");
                }
            }
            part => parts.push(part),
        }
    }
    Some(format!("{scheme}://{authority}/{}{query}", parts.join("/")))
}

/// Whether `ip` is an address of the public internet, by what the ranges are set aside for (IANA's
/// special-purpose registries). Of the IPv6 ones only those handed out to the internet are.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let reserved = match (a, b, c) {
        // This network, private ones, and this computer.
        (0 | 10 | 127, ..) | (172, 16..=31, _) | (192, 168, _) => true,
        // Carrier-grade NAT, and link-local.
        (100, 64..=127, _) | (169, 254, _) => true,
        // For protocols, 6to4 relays, documentation, and benchmarks.
        (192, 0, 0 | 2) | (192, 88, 99) | (198, 51, 100) | (203, 0, 113) => true,
        (198, 18 | 19, _) => true,
        // Multicast, reserved, and broadcast.
        (224.., ..) => true,
        _ => false,
    };
    !reserved
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    // NAT64: the IPv4 address at its end is the one reached.
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return is_public_v4(Ipv4Addr::from((u32::from(s[6]) << 16) | u32::from(s[7])));
    }
    // Loopback, IPv4-mapped, unique local, link-local and multicast ones are all outside this.
    let handed_out = (0x2000..=0x3fff).contains(&s[0]);
    let special = match s[0] {
        // For protocols, Teredo among them, and documentation.
        0x2001 => s[1] < 0x200 || s[1] == 0xdb8,
        // 6to4 has an IPv4 address in it, which may be any.
        0x2002 => true,
        0x3fff => s[1] < 0x1000,
        _ => false,
    };
    handed_out && !special
}

/// The networks this computer is in by addresses that are public ones: with IPv6 each device at home
/// has one, and so have some at a university.
#[derive(Debug, Clone, Default)]
pub struct Near {
    v4: Vec<(u32, u32)>,
    v6: Vec<u128>,
}

/// What a home gets of IPv6 at most times: one network for each of its parts, 256 in all.
const HOME: u32 = 56;

impl Near {
    pub fn now() -> Near {
        let read = |path| fs::read_to_string(path).unwrap_or_default();
        Near::of(&read("/proc/net/route"), &read("/proc/net/if_inet6"))
    }

    /// From what the kernel tells: IPv4 routes without a gateway, and IPv6 addresses of its own.
    fn of(routes: &str, addresses: &str) -> Near {
        let hex = |text: Option<&&str>| u32::from_str_radix(text?, 16).ok().map(u32::swap_bytes);
        let v4 = routes.lines().skip(1).filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (net, gateway) = (hex(fields.get(1))?, hex(fields.get(2))?);
            let mask = hex(fields.get(7))?;
            // A wider one is a VPN's, which takes everything.
            (gateway == 0 && mask.leading_ones() >= 16).then_some((net, mask))
        });
        let v6 = addresses.lines().filter_map(|line| {
            let ip = u128::from_str_radix(line.split_whitespace().next()?, 16).ok()?;
            is_public_v6(Ipv6Addr::from(ip)).then_some(ip)
        });
        Near {
            v4: v4.collect(),
            v6: v6.collect(),
        }
    }

    fn has(&self, ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(ip) => {
                let ip = u32::from(ip);
                self.v4.iter().any(|(net, mask)| ip & mask == *net)
            }
            IpAddr::V6(ip) => {
                let ip = u128::from(ip);
                self.v6.iter().any(|own| (own ^ ip) >> (128 - HOME) == 0)
            }
        }
    }
}

/// Looks a name up with `by`, and gives its addresses only when each is on the public internet and
/// none is near: those given are the ones connected to, so a name that means another computer the next
/// moment changes nothing.
#[derive(Debug)]
pub struct Checked<R> {
    pub by: R,
    pub near: Near,
    /// An address taken all the same: a test's site.
    pub also: Option<IpAddr>,
}

/// Why a name isn't connected to.
pub const NOT_PUBLIC: &str = "it is a computer in the user's own network, or this one, which isn't \
read";

impl<R: Resolver> Resolver for Checked<R> {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.by.resolve(uri, config, timeout)?;
        let taken = |ip: IpAddr| self.also == Some(ip) || (is_public(ip) && !self.near.has(ip));
        // One name for a computer outside and one inside is a trick, or a network's own.
        if found.is_empty() || !found.iter().all(|at| taken(at.ip())) {
            let why = io::Error::new(io::ErrorKind::PermissionDenied, NOT_PUBLIC);
            return Err(ureq::Error::Io(why));
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_public_internet_is_public() {
        for ip in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "127.8.8.8",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.170",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.7",
            "203.0.113.9",
            "224.0.0.251",
            "239.255.255.250",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::7f00:1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.1",
            "::ffff:8.8.8.8",
            "64:ff9b::7f00:1",
            "64:ff9b::10.0.0.1",
            "64:ff9b::192.168.1.1",
            "64:ff9b:1::808:808",
            "100::1",
            "2001::1",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            "2001:2::1",
            "2001:db8::1",
            "2002:7f00:1::",
            "2002:c0a8:101::1",
            "3fff:fff::1",
            "4000::1",
            "5f00::1",
            "fc00::1",
            "fd12:3456:789a::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "ff0e::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "1.1.1.1",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.0.1",
            "172.32.0.1",
            "192.0.1.1",
            "192.167.1.1",
            "198.17.0.1",
            "223.255.255.255",
            "2606:4700:4700::1111",
            "2a00:1450:4001::1",
            "2001:4860:4860::8888",
            "64:ff9b::1.1.1.1",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn the_own_network_is_near_also_with_public_addresses() {
        let routes = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\n\
             wld0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
             wld0\t00004C82\t00000000\t0001\t0\t0\t600\t0000FFFF\t0\t0\t0\n\
             wg0\t00000000\t00000000\t0001\t0\t0\t50\t00000080\t0\t0\t0\n";
        let addresses = "00000000000000000000000000000001 01 80 10 80 lo\n\
             2a02123456789a010000000000000005 03 40 00 00 wld0\n\
             fe800000000000000000000000000005 03 40 20 80 wld0\n";
        let near = Near::of(routes, addresses);
        // 130.76.0.0/16, a university's.
        for ip in [
            "130.76.4.4",
            "2a02:1234:5678:9a01::9",
            "2a02:1234:5678:9aff::1",
        ] {
            assert!(near.has(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["130.77.4.4", "1.1.1.1", "2a02:1234:5678:9b01::9"] {
            assert!(!near.has(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn an_address_names_a_public_site_and_nothing_else() {
        for (address, is) in [
            ("https://example.com/a?b=c#d", "https://example.com/a?b=c"),
            ("example.com/a", "https://example.com/a"),
            ("http://example.com/a", "https://example.com/a"),
            ("HTTPS://Example.com:443/", "https://Example.com:443/"),
            (
                "https://xn--bcher-kva.example.com/",
                "https://xn--bcher-kva.example.com/",
            ),
            (
                "https://de.wikipedia.org/wiki/Köln",
                "https://de.wikipedia.org/wiki/K%C3%B6ln",
            ),
        ] {
            let taken = asked(address, false).map(|uri| uri.to_string());
            assert_eq!(taken.as_deref(), Ok(is), "{address}");
        }
        for address in [
            "",
            "https://",
            "file:///etc/passwd",
            "ftp://example.com/",
            "javascript://example.com/%0aalert(1)",
            "https://localhost/",
            "https://router/",
            "https://router.lan/",
            "https://nas.local/",
            "https://printer.home.arpa/",
            "https://metadata.google.internal/",
            "https://a.localhost/",
            "https://127.0.0.1/",
            "https://127.1/",
            "https://2130706433/",
            "https://0x7f.0x0.0x0.0x1/",
            "https://0177.0.0.01/",
            "https://192.168.1.1/",
            "https://[::1]/",
            "https://[::ffff:127.0.0.1]/",
            "https://example.com./",
            "https://.example.com/",
            "https://user@example.com/",
            "https://user:pass@example.com/",
            "https://example.com@127.0.0.1/",
            "https://example.com:8443/",
            "https://example.com:80/",
            "https://example.com:/",
            "https://example.com\\@127.0.0.1/",
            "https://exam ple.com/",
            "https://example.com/a\nb",
            "https://ex%61mple.com/",
            "https://１２７.0.0.1/",
        ] {
            assert!(asked(address, false).is_err(), "{address}");
        }
    }

    #[test]
    fn an_address_carries_little_out() {
        let a = |n: usize| "a-".repeat(n / 2);
        assert!(asked(&format!("https://example.com/{}", a(200)), false).is_ok());
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let commit = format!("https://example.com/commit/{commit}");
        assert!(asked(&commit, false).is_ok());
        let title = "https://ja.wikipedia.org/wiki/日本の鉄道の歴史と現在の路線図一覧";
        assert!(asked(title, false).is_ok());
        for address in [
            format!("https://example.com/{}", a(400)),
            format!("https://example.com/?q={}", a(300)),
            format!("https://example.com/{}", "Q".repeat(65)),
            format!("https://example.com/?q={}", "%41".repeat(65)),
            format!("https://{}.example.com/", "a".repeat(41)),
            format!("https://{}example.com/", "a.".repeat(5)),
            format!("https://{}.{}.example.com/", "a".repeat(38), "b".repeat(38)),
        ] {
            assert!(asked(&address, false).is_err(), "{address}");
        }
        // A site leads on to longer ones: what is in those came from it.
        assert!(checked(&format!("https://example.com/?q={}", a(1000)), false).is_ok());
    }

    #[test]
    fn links_lead_on_from_their_page() {
        let from: Uri = "https://example.com/a/b/c.html?x=1".parse().unwrap();
        for (link, to) in [
            ("d.html", Some("https://example.com/a/b/d.html")),
            ("./d.html#top", Some("https://example.com/a/b/d.html")),
            ("../d.html", Some("https://example.com/a/d.html")),
            ("../../../../d", Some("https://example.com/d")),
            ("..", Some("https://example.com/a/")),
            ("/d?y=/../z", Some("https://example.com/d?y=/../z")),
            ("?y=2", Some("https://example.com/a/b/c.html?y=2")),
            ("//other.org/d", Some("https://other.org/d")),
            ("https://other.org/d", Some("https://other.org/d")),
            (
                "wiki/Talk:Page",
                Some("https://example.com/a/b/wiki/Talk:Page"),
            ),
            ("#top", None),
            ("", None),
            ("mailto:a@example.com", None),
            ("javascript:alert(1)", None),
            ("data:text/html,x", None),
        ] {
            assert_eq!(joined(&from, link).as_deref(), to, "{link}");
        }
    }
}
