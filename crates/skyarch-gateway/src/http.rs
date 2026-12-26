//! What the agents send: HTTP/1.1, one request a connection.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::Speaks;

/// The longest head of a request or an answer.
pub const HEAD: usize = 64 << 10;
/// The most headers.
pub const HEADERS: usize = 128;
/// The largest request: pictures and files of a long conversation.
pub const BODY: usize = 64 << 20;
/// How long the agent may take over each part of its request.
const SENDS_WITHIN: Duration = Duration::from_secs(60);

/// How long all of its head may take, until which nobody knows whose the connection is: so none can keep the others
/// from theirs for long.
const HEAD_WITHIN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

/// Why a request isn't passed on: the status, and words that tell nothing of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bad(pub u16, pub &'static str);

/// The head of a request, and what came of its body with it.
pub struct Request {
    pub method: String,
    /// With the query.
    pub path: String,
    /// Their names in small letters.
    pub headers: Vec<(String, String)>,
    begun: Vec<u8>,
}

impl Request {
    pub fn read(mut client: &TcpStream) -> Result<Request, Bad> {
        const CUT: Bad = Bad(400, "a request that was cut off");
        let until = Instant::now() + HEAD_WITHIN;
        let mut read = Vec::new();
        let mut part = [0; 16 << 10];
        loop {
            let left = until.saturating_duration_since(Instant::now());
            // None left is an error, too.
            client.set_read_timeout(Some(left)).map_err(|_| CUT)?;
            let n = client.read(&mut part).map_err(|_| CUT)?;
            if n == 0 {
                return Err(CUT);
            }
            read.extend_from_slice(&part[..n]);
            let mut headers = [httparse::EMPTY_HEADER; HEADERS];
            let mut request = httparse::Request::new(&mut headers);
            match request.parse(&read) {
                Ok(httparse::Status::Complete(end)) => {
                    let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec());
                    let headers: Result<Vec<_>, _> = request
                        .headers
                        .iter()
                        .map(|h| Ok((h.name.to_ascii_lowercase(), text(h.value)?)))
                        .collect::<Result<_, std::string::FromUtf8Error>>();
                    return Ok(Request {
                        method: request.method.unwrap_or_default().to_owned(),
                        path: request.path.unwrap_or_default().to_owned(),
                        headers: headers.map_err(|_| Bad(400, "a header that isn't text"))?,
                        begun: read.split_off(end),
                    });
                }
                Ok(httparse::Status::Partial) if read.len() < HEAD => {}
                Ok(httparse::Status::Partial) => return Err(Bad(431, "too long a head")),
                Err(_) => return Err(Bad(400, "not a request")),
            }
        }
    }

    /// The header `name`, if it is there once.
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut with = self.headers.iter().filter(|(n, _)| n == name);
        match (with.next(), with.next()) {
            (Some((_, value)), None) => Some(value),
            _ => None,
        }
    }

    fn has(&self, name: &str) -> bool {
        self.headers.iter().any(|(n, _)| n == name)
    }

    /// Whether a browser sent it for a page: it says so itself, and no page can have it not.
    pub fn is_of_a_page(&self) -> bool {
        self.headers
            .iter()
            .any(|(name, _)| name == "origin" || name.starts_with("sec-fetch-"))
    }

    /// The token, in whichever header the agent's protocol has it.
    pub fn token(&self) -> Option<&str> {
        let bearer = self.header("authorization").and_then(|value| {
            let (scheme, token) = value.split_once(' ')?;
            scheme.eq_ignore_ascii_case("bearer").then_some(token)
        });
        bearer
            .or_else(|| self.header("x-api-key"))
            .or_else(|| self.header("x-goog-api-key"))
            .map(str::trim)
    }

    /// The rest of the body.
    pub fn body(&self, mut client: &TcpStream) -> Result<Vec<u8>, Bad> {
        if self.has("transfer-encoding") {
            return Err(Bad(411, "a body of unknown length"));
        }
        let length: usize = self
            .header("content-length")
            .and_then(|length| length.trim().parse().ok())
            .ok_or(Bad(411, "a body of unknown length"))?;
        if length > BODY {
            return Err(Bad(413, "too large a request"));
        }
        if self.has("expect") && self.begun.len() < length {
            let go_on = client.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
            go_on.map_err(|_| Bad(400, "a request that was cut off"))?;
        }
        client
            .set_read_timeout(Some(SENDS_WITHIN))
            .map_err(|_| Bad(400, "a request that was cut off"))?;
        let mut body = Vec::with_capacity(length);
        body.extend_from_slice(&self.begun[..self.begun.len().min(length)]);
        let left = (length - body.len()) as u64;
        let read = client.take(left).read_to_end(&mut body);
        match read {
            Ok(_) if body.len() == length => Ok(body),
            _ => Err(Bad(400, "a request that was cut off")),
        }
    }
}

/// Whether `method` and `path` ask `model` something, in the protocol `speaks`.
pub fn is_for(speaks: Speaks, method: &str, path: &str, model: &str) -> bool {
    if method != "POST" {
        return false;
    }
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    match speaks {
        // Claude Code says `beta`; the features themselves are in a header.
        Speaks::Messages => {
            ["/v1/messages", "/v1/messages/count_tokens"].contains(&path)
                && ["", "beta=true"].contains(&query)
        }
        Speaks::Responses => path == "/v1/responses" && query.is_empty(),
        Speaks::Chat => path == "/v1/chat/completions" && query.is_empty(),
        Speaks::Gemini => {
            let asks = path
                .strip_prefix("/v1beta/models/")
                .and_then(|rest| rest.strip_prefix(model))
                .and_then(|rest| rest.strip_prefix(':'));
            matches!(
                (asks, query),
                (Some("generateContent" | "countTokens"), "")
                    | (Some("streamGenerateContent"), "" | "alt=sse")
            )
        }
    }
}

/// Whether the request `body` is for `model` and no other. One that names it twice isn't, as nobody knows
/// which the service would take, nor is one with OpenRouter's list of others to fall back on.
pub fn names(body: &[u8], model: &str) -> bool {
    #[derive(Deserialize)]
    struct Asked {
        model: String,
        models: Option<IgnoredAny>,
    }
    serde_json::from_slice::<Asked>(body)
        .is_ok_and(|asked| asked.model == model && asked.models.is_none())
}

/// Answers with why not, in the words each protocol's own errors have.
pub fn refuse(mut client: &TcpStream, bad: Bad) {
    let Bad(status, why) = bad;
    let body = serde_json::json!({
        "type": "error",
        "error": { "type": "skyarch", "code": status, "message": format!("skyarch: {why}") },
    })
    .to_string();
    let answer = format!(
        "HTTP/1.1 {status} Refused\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = client.write_all(answer.as_bytes());
    let _ = client.shutdown(std::net::Shutdown::Write);
    // What it still sends is read, or the system would take the answer back.
    let _ = client.set_read_timeout(Some(Duration::from_millis(200)));
    let mut rest = [0; 16 << 10];
    let mut most = BODY;
    // Not for as long as it likes: the connection counts until then.
    let until = Instant::now() + Duration::from_secs(2);
    while let Ok(n @ 1..) = client.read(&mut rest) {
        match most.checked_sub(n) {
            Some(left) if Instant::now() < until => most = left,
            _ => break,
        }
    }
}

/// Where a body in chunks (`Transfer-Encoding: chunked`) ends, and what is in it.
#[derive(Debug, Default)]
pub struct Chunks {
    state: State,
    /// Of the line with a chunk's size, or after the last one.
    line: Vec<u8>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Size,
    Data(u64),
    /// The end of the line after a chunk.
    After,
    Trailers,
    Done,
    Bad,
}

impl Chunks {
    /// Reads on; what is in the chunks goes to `into`. Says how many of the `bytes` belong to the body.
    pub fn read(&mut self, bytes: &[u8], mut into: Option<&mut Vec<u8>>) -> usize {
        let mut at = 0;
        while at < bytes.len() {
            match self.state {
                State::Done | State::Bad => break,
                State::Data(left) => {
                    let n = left.min((bytes.len() - at) as u64) as usize;
                    if let Some(into) = &mut into {
                        into.extend_from_slice(&bytes[at..at + n]);
                    }
                    at += n;
                    self.state = match left - n as u64 {
                        0 => State::After,
                        left => State::Data(left),
                    };
                }
                State::Size | State::After | State::Trailers => {
                    let byte = bytes[at];
                    at += 1;
                    if byte != b'\n' {
                        self.line.push(byte);
                        if self.line.len() > HEAD {
                            self.state = State::Bad;
                        }
                        continue;
                    }
                    let line = std::mem::take(&mut self.line);
                    let line = line.trim_ascii_end();
                    self.state = match self.state {
                        State::Size => {
                            let size = line.split(|b| *b == b';').next().unwrap_or_default();
                            let size = std::str::from_utf8(size.trim_ascii()).ok();
                            match size.and_then(|size| u64::from_str_radix(size, 16).ok()) {
                                Some(0) => State::Trailers,
                                Some(size) => State::Data(size),
                                None => State::Bad,
                            }
                        }
                        State::After if line.is_empty() => State::Size,
                        State::Trailers if line.is_empty() => State::Done,
                        State::Trailers => State::Trailers,
                        _ => State::Bad,
                    };
                }
            }
        }
        at
    }

    /// Whether nothing more follows, or nothing that makes sense.
    pub fn over(&self) -> bool {
        matches!(self.state, State::Done | State::Bad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_asks_the_model_is_passed_on() {
        let is = |speaks, path| is_for(speaks, "POST", path, "m-1");
        assert!(is(Speaks::Messages, "/v1/messages?beta=true"));
        assert!(is(Speaks::Messages, "/v1/messages/count_tokens"));
        assert!(is(Speaks::Responses, "/v1/responses"));
        assert!(is(Speaks::Chat, "/v1/chat/completions"));
        assert!(is(
            Speaks::Gemini,
            "/v1beta/models/m-1:streamGenerateContent?alt=sse"
        ));
        for (speaks, path) in [
            (Speaks::Messages, "/v1/messages/batches"),
            (Speaks::Messages, "/v1/files"),
            (Speaks::Responses, "/v1/responses/resp_1"),
            (Speaks::Chat, "/v1/responses"),
            (Speaks::Chat, "/v1/chat/completions/../files"),
            (Speaks::Chat, "//v1/chat/completions"),
            (Speaks::Chat, "/v1/chat/completions?key=x"),
            (Speaks::Gemini, "/v1beta/models/m-12:generateContent"),
            (Speaks::Gemini, "/v1beta/models/m-1:generateContent?key=x"),
            (Speaks::Gemini, "/v1beta/models/m-1:batchGenerateContent"),
            (Speaks::Gemini, "/v1beta/files"),
        ] {
            assert!(!is(speaks, path), "{path}");
        }
        assert!(!is_for(Speaks::Chat, "GET", "/v1/chat/completions", "m-1"));
    }

    #[test]
    fn a_request_names_its_model_once() {
        assert!(names(br#"{"model":"m","input":[{"model":"x"}]}"#, "m"));
        for body in [
            &br#"{"model":"other"}"#[..],
            br#"{"model":"m","model":"other"}"#,
            br#"{"model":"m","models":["other"]}"#,
            br#"{"input":"m"}"#,
            br#"["m"]"#,
            b"m",
        ] {
            assert!(!names(body, "m"), "{}", String::from_utf8_lossy(body));
        }
    }

    #[test]
    fn a_body_in_chunks_ends_where_it_ends() {
        let whole = b"4;x=y\r\nabcd\r\nB\r\nefghijklmno\r\n0\r\nT: 1\r\n\r\nnext";
        for step in [1, 3, 7, whole.len()] {
            let (mut chunks, mut text, mut read) = (Chunks::default(), Vec::new(), 0);
            for part in whole.chunks(step) {
                read += chunks.read(part, Some(&mut text));
            }
            assert!(chunks.over());
            assert_eq!(text, b"abcdefghijklmno");
            assert_eq!(&whole[read..], b"next");
        }
        let mut chunks = Chunks::default();
        chunks.read(b"4\r\nab", None);
        assert!(!chunks.over());
        let mut chunks = Chunks::default();
        chunks.read(b"no size\r\n", None);
        assert!(chunks.over());
    }
}
