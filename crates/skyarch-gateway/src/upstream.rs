//! The service's side: the request goes there with the key, and the answer comes back as it is.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use rustls_platform_verifier::Verifier;

use crate::http::{Bad, Chunks, HEAD, HEADERS, Request};
use crate::process::left_within;
use crate::{Grant, KeyIn, Speaks};

/// How long one address of the service may take to answer the telephone.
const CONNECTS_WITHIN: Duration = Duration::from_secs(8);
/// How long the service may think without a word: some models do so for minutes, and a model on this
/// computer reads for as long.
const SPEAKS_WITHIN: Duration = Duration::from_secs(15 * 60);
/// The longest an answer may take in all.
const ANSWERS_WITHIN: Duration = Duration::from_secs(60 * 60);
/// The longest error that is looked through and passed on.
const ERROR: usize = 1 << 20;

/// The headers of a request that aren't the service's business, or are said anew.
const NOT_PASSED: [&str; 17] = [
    "host",
    "connection",
    "keep-alive",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "expect",
    "cookie",
    "content-length",
    // In place of the token there is the key.
    "authorization",
    "x-api-key",
    "x-goog-api-key",
    // An answer is looked at where it is an error.
    "accept-encoding",
    "forwarded",
];
/// The same of an answer.
const NOT_RETURNED: [&str; 6] = [
    "connection",
    "keep-alive",
    "set-cookie",
    "alt-svc",
    "location",
    "strict-transport-security",
];

/// Whose word is taken for which computer is the service's.
#[derive(Debug, Clone)]
pub struct Roots(Arc<ClientConfig>);

impl Roots {
    /// Those of the system, as for the browser.
    pub fn system() -> Result<Roots, rustls::Error> {
        Roots::with([])
    }

    /// Those and `more`.
    pub fn with(
        more: impl IntoIterator<Item = CertificateDer<'static>>,
    ) -> Result<Roots, rustls::Error> {
        let provider: Arc<CryptoProvider> = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let verifier = Verifier::new_with_extra_roots(more, provider.clone())?;
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            // The dangerous part would be another than the platform's.
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Roots(Arc::new(config)))
    }
}

/// The parts of `https://host:port/path`.
struct Address<'a> {
    secure: bool,
    host: &'a str,
    port: u16,
    /// The host as a request names it.
    authority: &'a str,
    path: &'a str,
}

impl<'a> Address<'a> {
    fn of(url: &'a str) -> Option<Address<'a>> {
        let (scheme, rest) = url.split_once("://")?;
        let secure = match scheme {
            "https" => true,
            "http" => false,
            _ => return None,
        };
        let (authority, path) = match rest.find('/') {
            Some(at) => (&rest[..at], rest[at..].trim_end_matches('/')),
            None => (rest, ""),
        };
        let usual = if secure { 443 } else { 80 };
        let (host, port) = match authority.strip_prefix('[') {
            Some(v6) => {
                let (host, port) = v6.split_once(']')?;
                (host, port.strip_prefix(':'))
            }
            None => match authority.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            },
        };
        let port = port.map_or(Some(usual), |port| port.parse().ok())?;
        let fine = |c: char| c.is_ascii_graphic() && !"@?#\\".contains(c);
        (!host.is_empty() && rest.chars().all(fine)).then_some(Address {
            secure,
            host,
            port,
            authority,
            path,
        })
    }
}

/// The connection to the service.
enum Wire {
    Plain(TcpStream),
    Secure(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for Wire {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        match self {
            Wire::Plain(stream) => stream.read(into),
            Wire::Secure(stream) => stream.read(into),
        }
    }
}

impl Write for Wire {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Wire::Plain(stream) => stream.write(bytes),
            Wire::Secure(stream) => stream.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Wire::Plain(stream) => stream.flush(),
            Wire::Secure(stream) => stream.flush(),
        }
    }
}

/// Whether `ip` is this computer or on its own network: a private or link-local address.
fn is_at_home(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

/// Whether the key may go to `ip`: over the internet only where nobody on the way can read it.
fn may_have_key(at: &Address<'_>, grant: &Grant, ip: IpAddr) -> bool {
    at.secure || grant.key.is_none() || is_at_home(ip)
}

/// Connects to the first address of the service that answers, those of the kind that did last time first:
/// where a network has no IPv6 of use, that isn't found out again with each request.
fn connect(at: &Address<'_>) -> Option<TcpStream> {
    static V4_ANSWERED: AtomicBool = AtomicBool::new(false);
    let mut all: Vec<_> = (at.host, at.port).to_socket_addrs().ok()?.collect();
    if V4_ANSWERED.load(Ordering::Relaxed) {
        all.sort_by_key(|address| address.is_ipv6());
    }
    all.iter().find_map(|address| {
        let stream = TcpStream::connect_timeout(address, CONNECTS_WITHIN).ok()?;
        V4_ANSWERED.store(address.is_ipv4(), Ordering::Relaxed);
        Some(stream)
    })
}

const UNREACHABLE: Bad = Bad(502, "the service can't be reached");
const BROKE_OFF: Bad = Bad(502, "the service broke off");

/// Hands the connection to the service back when the agent has left: the service then stops, too, and
/// what it wouldn't have said isn't paid for.
struct Watch(Arc<AtomicBool>);

impl Watch {
    fn start(client: &TcpStream, service: &TcpStream) -> io::Result<Watch> {
        let (client, service) = (client.try_clone()?, service.try_clone()?);
        let done = Arc::new(AtomicBool::new(false));
        let over = done.clone();
        let until = Instant::now() + ANSWERS_WITHIN;
        thread::Builder::new().spawn(move || {
            while !over.load(Ordering::SeqCst) {
                if left_within(&client, 250) || Instant::now() > until {
                    let _ = service.shutdown(Shutdown::Both);
                    return;
                }
            }
        })?;
        Ok(Watch(done))
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// How the service took a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Answered,
    KeyRefused,
    /// It has nothing at this address, whatever the model.
    NoSuchAddress,
    Failed,
}

/// Passes `request` on as `grant` says, and the answer back to `client`. An error is one of the time before anything was
/// answered.
pub fn pass(
    mut client: &TcpStream,
    request: &Request,
    body: &[u8],
    grant: &Grant,
    roots: &Roots,
) -> Result<Outcome, Bad> {
    let at = Address::of(&grant.url).ok_or(Bad(502, "the service has no address"))?;
    let stream = connect(&at).ok_or(UNREACHABLE)?;
    // Whatever its name says: where it really leads.
    let to = stream.peer_addr().map_err(|_| UNREACHABLE)?.ip();
    if !may_have_key(&at, grant, to) {
        return Err(Bad(502, "the key isn't sent over the internet in the open"));
    }
    stream
        .set_read_timeout(Some(SPEAKS_WITHIN))
        .and_then(|()| stream.set_write_timeout(Some(Duration::from_secs(120))))
        .and_then(|()| stream.set_nodelay(true))
        .and_then(|()| client.set_write_timeout(Some(Duration::from_secs(120))))
        .map_err(|_| UNREACHABLE)?;
    let _watch = Watch::start(client, &stream).map_err(|_| UNREACHABLE)?;
    let mut wire = if at.secure {
        let name = ServerName::try_from(at.host.to_owned()).map_err(|_| UNREACHABLE)?;
        let mut tls = ClientConnection::new(roots.0.clone(), name).map_err(|_| UNREACHABLE)?;
        let mut stream = stream;
        // Before a word of the request: whose computer it is.
        while tls.is_handshaking() {
            tls.complete_io(&mut stream).map_err(|e| {
                let certificate = e
                    .get_ref()
                    .and_then(|e| e.downcast_ref::<rustls::Error>())
                    .is_some_and(|e| matches!(e, rustls::Error::InvalidCertificate(_)));
                match certificate {
                    true => Bad(502, "the service's certificate isn't valid"),
                    false => UNREACHABLE,
                }
            })?;
        }
        Wire::Secure(Box::new(StreamOwned::new(tls, stream)))
    } else {
        Wire::Plain(stream)
    };
    wire.write_all(&head(request, body, grant, &at)?)
        .and_then(|()| wire.write_all(body))
        .and_then(|()| wire.flush())
        .map_err(|_| BROKE_OFF)?;
    let (answer, begun) = Answer::read(&mut wire)?;
    if (300..400).contains(&answer.status) {
        // It would be asked with the key, wherever it is.
        return Err(Bad(502, "the service is somewhere else now"));
    }
    if answer.status >= 400 {
        return Ok(error(client, &mut wire, answer, begun, grant));
    }
    // From here on the agent sees for itself when something breaks off: the answer isn't whole then.
    let _ = client
        .write_all(&answer.head(None))
        .and_then(|()| answer.rest(&mut wire, begun, |part| client.write_all(part)));
    Ok(Outcome::Answered)
}

/// The head of the request to the service.
fn head(request: &Request, body: &[u8], grant: &Grant, at: &Address<'_>) -> Result<Vec<u8>, Bad> {
    let path = match grant.bare {
        true => request.path.strip_prefix("/v1").unwrap_or(&request.path),
        false => &request.path,
    };
    let mut head = format!(
        "{} {}{} HTTP/1.1\r\nhost: {}\r\nconnection: close\r\naccept-encoding: identity\r\n\
         content-length: {}\r\n",
        request.method,
        at.path,
        path,
        at.authority,
        body.len()
    );
    for (name, value) in &request.headers {
        if !NOT_PASSED.contains(&name.as_str()) {
            head += &format!("{name}: {value}\r\n");
        }
    }
    if let Some(key) = &grant.key {
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Bad(502, "the key kept isn't one"));
        }
        head += &match grant.key_in {
            KeyIn::Bearer => format!("authorization: Bearer {key}\r\n"),
            KeyIn::XApiKey => format!("x-api-key: {key}\r\n"),
            KeyIn::XGoogApiKey => format!("x-goog-api-key: {key}\r\n"),
        };
    }
    head += "\r\n";
    Ok(head.into_bytes())
}

/// The head of an answer.
struct Answer {
    status: u16,
    headers: Vec<(String, Vec<u8>)>,
    ends: Ends,
}

/// Where its body ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    After(u64),
    InChunks,
    WithTheConnection,
}

impl Answer {
    /// Reads it, and what came with it of the body.
    fn read(wire: &mut Wire) -> Result<(Answer, Vec<u8>), Bad> {
        let mut read = Vec::new();
        let mut part = [0; 16 << 10];
        loop {
            let mut headers = [httparse::EMPTY_HEADER; HEADERS];
            let mut answer = httparse::Response::new(&mut headers);
            match answer.parse(&read) {
                // "Continue" and the like come before the answer.
                Ok(httparse::Status::Complete(end)) if answer.code.is_some_and(|c| c < 200) => {
                    read.drain(..end);
                    continue;
                }
                Ok(httparse::Status::Complete(end)) => {
                    let headers: Vec<(String, Vec<u8>)> = answer
                        .headers
                        .iter()
                        .map(|h| (h.name.to_ascii_lowercase(), h.value.to_vec()))
                        .collect();
                    let status = answer.code.unwrap_or(502);
                    let ends = ends(&headers, status).ok_or(BROKE_OFF)?;
                    let answer = Answer {
                        status,
                        headers,
                        ends,
                    };
                    return Ok((answer, read.split_off(end)));
                }
                Ok(httparse::Status::Partial) if read.len() < HEAD => {}
                _ => return Err(BROKE_OFF),
            }
            match wire.read(&mut part) {
                Ok(n @ 1..) => read.extend_from_slice(&part[..n]),
                _ => return Err(BROKE_OFF),
            }
        }
    }

    /// The head for the agent. `length`: of another body than the service's.
    fn head(&self, length: Option<usize>) -> Vec<u8> {
        let mut head =
            format!("HTTP/1.1 {} Answer\r\nconnection: close\r\n", self.status).into_bytes();
        for (name, value) in &self.headers {
            let framing = ["content-length", "transfer-encoding"].contains(&name.as_str());
            if NOT_RETURNED.contains(&name.as_str()) || framing && length.is_some() {
                continue;
            }
            head.extend_from_slice(name.as_bytes());
            head.extend_from_slice(b": ");
            head.extend_from_slice(value);
            head.extend_from_slice(b"\r\n");
        }
        if let Some(length) = length {
            head.extend_from_slice(format!("content-length: {length}\r\n").as_bytes());
        }
        head.extend_from_slice(b"\r\n");
        head
    }

    /// Gives `each` part of the body as it comes, as it was sent, from what was `begun`.
    fn rest(
        &self,
        wire: &mut Wire,
        begun: Vec<u8>,
        mut each: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut chunks = Chunks::default();
        let mut left = match self.ends {
            Ends::After(length) => length,
            _ => u64::MAX,
        };
        let mut part = begun;
        let mut buffer = vec![0; 32 << 10];
        loop {
            let its = match self.ends {
                Ends::InChunks => chunks.read(&part, None),
                _ => part.len().min(usize::try_from(left).unwrap_or(usize::MAX)),
            };
            left -= its as u64;
            if its > 0 {
                each(&part[..its])?;
            }
            if left == 0 || chunks.over() {
                return Ok(());
            }
            let n = wire.read(&mut buffer)?;
            if n == 0 {
                return match self.ends {
                    Ends::WithTheConnection => Ok(()),
                    _ => Err(io::ErrorKind::UnexpectedEof.into()),
                };
            }
            part.clear();
            part.extend_from_slice(&buffer[..n]);
        }
    }
}

fn ends(headers: &[(String, Vec<u8>)], status: u16) -> Option<Ends> {
    let of = |name: &str| headers.iter().find(|(n, _)| n == name).map(|(_, v)| v);
    if status == 204 {
        return Some(Ends::After(0));
    }
    if let Some(encoding) = of("transfer-encoding") {
        return encoding
            .eq_ignore_ascii_case(b"chunked")
            .then_some(Ends::InChunks);
    }
    let Some(length) = of("content-length") else {
        return Some(Ends::WithTheConnection);
    };
    let length = std::str::from_utf8(length).ok()?.trim().parse().ok()?;
    Some(Ends::After(length))
}

/// Passes an error on whole, without the key where the service repeats it. Says which it is.
fn error(
    mut client: &TcpStream,
    wire: &mut Wire,
    answer: Answer,
    begun: Vec<u8>,
    grant: &Grant,
) -> Outcome {
    let (mut said, mut chunks) = (Vec::new(), Chunks::default());
    let in_chunks = answer.ends == Ends::InChunks;
    // One that breaks off, or is too long, is passed on as far as it came.
    let _ = answer.rest(wire, begun, |part| {
        if in_chunks {
            chunks.read(part, Some(&mut said));
        } else {
            said.extend_from_slice(part);
        }
        match said.len() > ERROR {
            true => Err(io::ErrorKind::FileTooLarge.into()),
            false => Ok(()),
        }
    });
    said.truncate(ERROR);
    if let Some(key) = &grant.key {
        said = without(&said, key.as_bytes());
    }
    let refused = answer.status == 401
        // Google's word for it.
        || grant.speaks == Speaks::Gemini
            && answer.status == 400
            && said.windows(15).any(|at| at == b"API_KEY_INVALID");
    let _ = client
        .write_all(&answer.head(Some(said.len())))
        .and_then(|()| client.write_all(&said));
    // One that doesn't know the model says which.
    let names_it = || {
        let model = grant.model.as_bytes();
        !model.is_empty() && said.windows(model.len()).any(|at| at == model)
    };
    match answer.status {
        _ if refused => Outcome::KeyRefused,
        405 | 501 => Outcome::NoSuchAddress,
        404 if !names_it() && !said.windows(5).any(|at| at.eq_ignore_ascii_case(b"model")) => {
            Outcome::NoSuchAddress
        }
        _ => Outcome::Failed,
    }
}

/// `text` with stars for `key`.
fn without(text: &[u8], key: &[u8]) -> Vec<u8> {
    let mut left = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if !key.is_empty() && text[at..].starts_with(key) {
            left.extend_from_slice(b"***");
            at += key.len();
        } else {
            left.push(text[at]);
            at += 1;
        }
    }
    left
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_in_the_open_stays_at_home() {
        let grant = |key: Option<&str>| Grant {
            token: String::new(),
            key: key.map(str::to_owned),
            key_in: KeyIn::Bearer,
            url: String::new(),
            bare: false,
            speaks: Speaks::Chat,
            model: String::new(),
            requests: 1,
        };
        let may = |url: &str, key: Option<&str>, ip: &str| {
            let at = Address::of(url).unwrap();
            may_have_key(&at, &grant(key), ip.parse().unwrap())
        };
        for home in [
            "127.0.0.1",
            "192.168.1.2",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(may("http://nas", Some("k"), home), "{home}");
        }
        for away in ["8.8.8.8", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert!(!may("http://nas.local", Some("k"), away), "{away}");
            assert!(may("http://nas.local", None, away) && may("https://a", Some("k"), away));
        }
    }

    #[test]
    fn an_address_has_its_parts() {
        let parts = |url| Address::of(url).map(|a| (a.secure, a.host, a.port, a.path));
        assert_eq!(
            parts("https://openrouter.ai/api/"),
            Some((true, "openrouter.ai", 443, "/api"))
        );
        assert_eq!(
            parts("http://127.0.0.1:8181"),
            Some((false, "127.0.0.1", 8181, ""))
        );
        assert_eq!(parts("http://[::1]:80/v"), Some((false, "::1", 80, "/v")));
        for url in [
            "ftp://x",
            "https://",
            "https://a b",
            "https://x@y",
            "https://x:y",
            "https://x/a\r\nb: c",
        ] {
            assert_eq!(parts(url), None, "{url}");
        }
    }

    #[test]
    fn a_key_goes_out_of_an_error() {
        assert_eq!(without(b"bad sk-1 and sk-1", b"sk-1"), b"bad *** and ***");
        assert_eq!(without(b"bad", b""), b"bad");
    }
}
