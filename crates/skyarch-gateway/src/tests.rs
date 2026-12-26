//! The gateway against a stand-in for a service, on this computer.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::*;

const KEY: &str = "sk-the-persons-own-key";
const TOKEN: &str = "a-token-of-this-run";
const BODY: &str = r#"{"model":"m-1","messages":[]}"#;
const FINE: &str =
    "HTTP/1.1 200 OK\r\nx-of: service\r\nset-cookie: a=b\r\ncontent-length: 2\r\n\r\nok";

/// A service that gives every connection the same answer.
struct Service {
    url: String,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Service {
    fn new(answer: &'static str) -> Service {
        Service::with(move |mut stream| {
            let _ = stream.write_all(answer.as_bytes());
        })
    }

    fn with(answer: impl Fn(TcpStream) + Send + 'static) -> Service {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api", listener.local_addr().unwrap());
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let kept = seen.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let request = whole(&mut stream);
                kept.lock().unwrap().push(request);
                answer(stream);
            }
        });
        Service { url, seen }
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

/// A request with its body.
fn whole(stream: &mut TcpStream) -> String {
    let (mut read, mut part) = (Vec::new(), [0; 4096]);
    loop {
        let n = stream.read(&mut part).unwrap();
        read.extend_from_slice(&part[..n]);
        let text = String::from_utf8_lossy(&read);
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .map_or(0, |length| length.parse().unwrap());
            if body.len() >= length {
                return text.into_owned();
            }
        }
        assert!(n > 0, "the request was cut off");
    }
}

/// A gateway with one grant for `url`, and what it tells.
fn gateway(url: &str, requests: u32) -> (Arc<Gate>, Receiver<Told>) {
    gateway_at(url, false, requests)
}

fn gateway_at(url: &str, bare: bool, requests: u32) -> (Arc<Gate>, Receiver<Told>) {
    let (tell, told): (Sender<Told>, _) = mpsc::channel();
    let tell = Mutex::new(tell);
    let tell = Box::new(move |one| {
        let _ = tell.lock().unwrap().send(one);
    });
    let gate = listen(Roots::system().unwrap(), tell).unwrap();
    assert_eq!(told.recv().unwrap(), Told::Port(gate.port));
    let grant = Grant {
        token: TOKEN.into(),
        key: Some(KEY.into()),
        key_in: KeyIn::Bearer,
        bare,
        url: url.into(),
        speaks: Speaks::Chat,
        model: "m-1".into(),
        requests,
    };
    gate.order(Order::Allow { id: 1, grant });
    gate.order(Order::Bind {
        id: 1,
        pid: std::process::id(),
    });
    (gate, told)
}

fn request(gate: &Gate, token: &str, more: &str, body: &str) -> String {
    format!(
        "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {token}\r\n\
         {more}Content-Length: {}\r\n\r\n{body}",
        gate.port,
        body.len()
    )
}

fn send(gate: &Gate, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", gate.port)).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    String::from_utf8(answer).unwrap()
}

fn status(answer: &str) -> &str {
    answer.split(' ').nth(1).unwrap_or_default()
}

fn ask(gate: &Gate) -> String {
    send(gate, &request(gate, TOKEN, "", BODY))
}

#[test]
fn the_service_gets_the_key_and_the_agent_never_does() {
    let service = Service::new(FINE);
    let (gate, _told) = gateway(&service.url, 5);
    let more = "X-Api-Key: other\r\nCookie: c=d\r\nX-Feature: on\r\n";
    let answer = send(&gate, &request(&gate, TOKEN, more, BODY));
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.ends_with("\r\n\r\nok"));
    assert!(answer.contains("x-of: service") && !answer.contains("set-cookie"));
    let seen = service.seen();
    let (head, body) = seen[0].split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("POST /api/v1/chat/completions HTTP/1.1\r\n"));
    assert!(head.contains(&format!("authorization: Bearer {KEY}")));
    assert!(head.contains("x-feature: on"));
    for gone in [TOKEN, "other", "c=d"] {
        assert!(!head.contains(gone), "{gone}");
    }
    assert_eq!(body, BODY);
}

#[test]
fn others_are_refused_before_anything_goes_out() {
    let service = Service::new(FINE);
    let (gate, _told) = gateway(&service.url, 5);
    let of = |more: &str, body: &str| {
        status(&send(&gate, &request(&gate, TOKEN, more, body))).to_owned()
    };
    assert_eq!(
        status(&send(&gate, &request(&gate, "guess", "", BODY))),
        "401"
    );
    assert_eq!(of("Origin: https://evil.example\r\n", BODY), "403");
    assert_eq!(of("Sec-Fetch-Site: cross-site\r\n", BODY), "403");
    assert_eq!(of("", r#"{"model":"m-2"}"#), "403");
    assert_eq!(of("Transfer-Encoding: chunked\r\n", BODY), "411");
    let good = request(&gate, TOKEN, "", BODY);
    let named = good.replace("Host: 127.0.0.1", "Host: evil.example");
    assert_eq!(status(&send(&gate, &named)), "403");
    let files = good.replace("chat/completions", "files");
    assert_eq!(status(&send(&gate, &files)), "404");
    let large = good.replace("Content-Length: ", "Content-Length: 99999999");
    assert_eq!(status(&send(&gate, &large)), "413");
    gate.order(Order::End { id: 1 });
    assert_eq!(status(&send(&gate, &good)), "401");
    assert!(service.seen().is_empty());
}

#[test]
fn a_token_is_of_its_process_alone() {
    let service = Service::new(FINE);
    let (gate, _told) = gateway(&service.url, 5);
    let mut other = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    gate.order(Order::Bind {
        id: 1,
        pid: other.id(),
    });
    assert_eq!(status(&ask(&gate)), "403");
    other.kill().unwrap();
    other.wait().unwrap();
    // A process that has ended has none.
    assert_eq!(status(&ask(&gate)), "403");
    assert!(service.seen().is_empty());
}

#[test]
fn the_person_is_asked_once_when_the_requests_are_used_up() {
    let service = Service::new(FINE);
    let (gate, told) = gateway(&service.url, 1);
    assert_eq!(status(&ask(&gate)), "200");
    assert_eq!(told.recv().unwrap(), Told::Spoken { id: 1 });
    let waiting: Vec<_> = (0..2)
        .map(|_| {
            let gate = gate.clone();
            thread::spawn(move || status(&ask(&gate)).to_owned())
        })
        .collect();
    let limit = Duration::from_secs(5);
    assert_eq!(told.recv_timeout(limit).unwrap(), Told::UsedUp { id: 1 });
    assert!(told.recv_timeout(LOOK * 3).is_err(), "told once");
    assert_eq!(service.seen().len(), 1);
    gate.order(Order::More { id: 1, requests: 2 });
    for one in waiting {
        assert_eq!(one.join().unwrap(), "200");
    }
    let gate2 = gate.clone();
    let last = thread::spawn(move || status(&ask(&gate2)).to_owned());
    assert_eq!(told.recv_timeout(limit).unwrap(), Told::UsedUp { id: 1 });
    gate.order(Order::NoMore { id: 1 });
    assert_eq!(last.join().unwrap(), "403");
    assert_eq!(service.seen().len(), 3);
}

#[test]
fn one_that_dawdles_over_its_head_is_let_go() {
    let (gate, _told) = gateway("http://127.0.0.1:9", 1);
    let mut stream = TcpStream::connect(("127.0.0.1", gate.port)).unwrap();
    let began = Instant::now();
    stream.write_all(b"POST / HTTP/1.1\r\nx: ").unwrap();
    // Each byte comes in time.
    while stream.write_all(b"y").is_ok() && began.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(50));
    }
    assert!(began.elapsed() < Duration::from_secs(5));
}

#[test]
fn whether_a_service_can_be_asked_so_is_told_once() {
    let limit = Duration::from_secs(5);
    let told_by = |answer: &'static str| {
        let service = Service::new(answer);
        let (gate, told) = gateway(&service.url, 5);
        for _ in 0..2 {
            ask(&gate);
        }
        let first = told.recv_timeout(limit).ok();
        assert!(told.recv_timeout(LOOK).is_err(), "{answer}");
        first
    };
    assert_eq!(told_by(FINE), Some(Told::Spoken { id: 1 }));
    let none = "HTTP/1.1 404 No\r\ncontent-length: 9\r\n\r\nNot Found";
    assert_eq!(told_by(none), Some(Told::NotSpoken { id: 1 }));
    let other = "HTTP/1.1 405 No\r\ncontent-length: 0\r\n\r\n";
    assert_eq!(told_by(other), Some(Told::NotSpoken { id: 1 }));
}

#[test]
fn a_model_that_is_missing_says_nothing_of_the_service() {
    for answer in [
        "HTTP/1.1 404 No\r\ncontent-length: 13\r\n\r\nThe m-1? None",
        "HTTP/1.1 404 No\r\ncontent-length: 13\r\n\r\nUnknown Model",
        "HTTP/1.1 500 No\r\ncontent-length: 0\r\n\r\n",
    ] {
        let service = Service::new(answer);
        let (gate, told) = gateway(&service.url, 5);
        ask(&gate);
        assert!(told.recv_timeout(LOOK).is_err(), "{answer}");
    }
}

#[test]
fn a_service_without_v1_is_asked_without() {
    let service = Service::new(FINE);
    let (gate, _told) = gateway_at(&service.url, true, 5);
    ask(&gate);
    assert!(service.seen()[0].starts_with("POST /api/chat/completions HTTP/1.1\r\n"));
}

#[test]
fn a_refused_key_is_tried_once() {
    let service = Service::new(
        "HTTP/1.1 401 No\r\ntransfer-encoding: chunked\r\n\r\n1b\r\nwrong: sk-the-persons-own-k\r\n2\r\ney\r\n0\r\n\r\n",
    );
    let (gate, told) = gateway(&service.url, 9);
    let answer = ask(&gate);
    assert_eq!(status(&answer), "401");
    assert!(answer.ends_with("\r\n\r\nwrong: ***"), "{answer}");
    assert!(!answer.contains("chunked"));
    assert_eq!(told.recv().unwrap(), Told::KeyRefused { id: 1 });
    for _ in 0..3 {
        assert_eq!(status(&ask(&gate)), "401");
    }
    assert_eq!(service.seen().len(), 1);
    assert!(told.try_recv().is_err());
}

#[test]
fn a_redirect_is_not_followed() {
    let service = Service::new(
        "HTTP/1.1 307 There\r\nlocation: https://evil.example/\r\ncontent-length: 0\r\n\r\n",
    );
    let (gate, _told) = gateway(&service.url, 9);
    let answer = ask(&gate);
    assert_eq!(status(&answer), "502");
    assert!(!answer.contains("evil"));
}

#[test]
fn an_answer_comes_as_it_is_made() {
    let (go, wait) = mpsc::channel::<()>();
    let service = Service::with(move |mut stream| {
        let head = "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n3\r\none\r\n";
        stream.write_all(head.as_bytes()).unwrap();
        wait.recv().unwrap();
        stream.write_all(b"3\r\ntwo\r\n0\r\n\r\n").unwrap();
    });
    let (gate, _told) = gateway(&service.url, 9);
    let mut stream = TcpStream::connect(("127.0.0.1", gate.port)).unwrap();
    let limit = Duration::from_secs(5);
    stream.set_read_timeout(Some(limit)).unwrap();
    let asked = request(&gate, TOKEN, "", BODY);
    stream.write_all(asked.as_bytes()).unwrap();
    let (mut read, mut part) = (String::new(), [0; 512]);
    while !read.ends_with("one\r\n") {
        let n = stream
            .read(&mut part)
            .expect("the first part comes by itself");
        read += std::str::from_utf8(&part[..n]).unwrap();
    }
    go.send(()).unwrap();
    stream.read_to_string(&mut read).unwrap();
    assert!(
        read.ends_with("3\r\none\r\n3\r\ntwo\r\n0\r\n\r\n"),
        "{read}"
    );
}

#[test]
fn the_service_is_left_when_the_agent_leaves() {
    let (left, was_left) = mpsc::channel();
    let service = Service::with(move |mut stream| {
        stream.write_all(b"HTTP/1.1 200 OK\r\n\r\nbegun").unwrap();
        let limit = Duration::from_secs(10);
        stream.set_read_timeout(Some(limit)).unwrap();
        let ended = matches!(stream.read(&mut [0; 16]), Ok(0));
        left.send(ended).unwrap();
    });
    let (gate, _told) = gateway(&service.url, 9);
    let mut stream = TcpStream::connect(("127.0.0.1", gate.port)).unwrap();
    let asked = request(&gate, TOKEN, "", BODY);
    stream.write_all(asked.as_bytes()).unwrap();
    assert!(stream.read(&mut [0; 64]).unwrap() > 0);
    let start = Instant::now();
    stream.shutdown(Shutdown::Both).unwrap();
    drop(stream);
    assert!(was_left.recv().unwrap());
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[test]
fn nothing_printed_has_a_key() {
    let grant = Grant {
        token: TOKEN.into(),
        key: Some(KEY.into()),
        key_in: KeyIn::Bearer,
        bare: false,
        url: "https://models.example.com".into(),
        speaks: Speaks::Chat,
        model: "m".into(),
        requests: 1,
    };
    let printed = format!("{:?}", Order::Allow { id: 1, grant });
    assert!(
        !printed.contains(KEY) && !printed.contains(TOKEN),
        "{printed}"
    );
}
