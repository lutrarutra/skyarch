//! Model interfaces and the OpenAI-compatible chat client.
//!
//! [`TurnModel`]: send a turn (instructions, text, a screenshot, the JSON schema the reply must
//! follow), get back the reply as JSON. [`ChatClient`] speaks the OpenAI-compatible chat API with
//! images and a JSON schema for the reply, which `llama-server` serves (and so do Ollama, LM Studio
//! and vLLM). The schema is enforced by the server as a grammar, so the reply always parses; the
//! agent still validates what it says.
//!
//! [`Profile`] holds what differs between models, such as how they give screen positions.

mod claude;
mod list;
pub mod tested;
mod usage;

pub use claude::ClaudeClient;
pub use list::{About, At, Like, Listing, Offered, Price, Speaks, Unlisted, list};
pub use usage::{Meter, Rate, Use, of_message};

use std::fmt;
use std::time::{Duration, Instant};

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// How much a model thinks before it replies, least first. Which levels a model takes differs
/// (`skyarch_models::efforts`): one it doesn't take is an error at its server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Effort {
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl Effort {
    /// Every level, least first.
    pub const ALL: [Effort; 6] = [
        Effort::Minimal,
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::XHigh,
        Effort::Max,
    ];

    /// As Anthropic and OpenAI both write it.
    pub fn as_str(self) -> &'static str {
        match self {
            Effort::Minimal => "minimal",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "xhigh",
            Effort::Max => "max",
        }
    }

    /// The level written `name`.
    pub fn named(name: &str) -> Option<Effort> {
        Effort::ALL.into_iter().find(|e| e.as_str() == name)
    }
}

/// One request to a model: everything it needs to choose a reply.
#[derive(Debug, Clone)]
pub struct Turn<'a> {
    /// What the model is and does (the system message).
    pub instructions: &'a str,
    /// The request and its context.
    pub text: String,
    /// A screenshot, as PNG.
    pub image: Option<&'a [u8]>,
    /// The user's own pictures and documents, before the text.
    pub files: &'a [File],
    /// The JSON schema the reply must follow.
    pub schema: &'a Value,
    /// The most tokens the reply may take.
    pub max_tokens: u32,
    /// How much to think, for a model that takes this level. None: nothing is sent, and the
    /// model's own default holds.
    pub effort: Option<Effort>,
}

impl Turn<'_> {
    /// The most tokens to allow a hosted model, whose thinking counts against the limit as well as
    /// the reply. Only what is used is billed.
    pub(crate) fn hosted_limit(&self) -> u32 {
        let thinking = if self.effort >= Some(Effort::XHigh) {
            64_000
        } else {
            16_000
        };
        self.max_tokens.max(thinking)
    }
}

/// `tokens`, or fewer where the model gives no more.
pub(crate) fn within(tokens: u32, longest: Option<u32>) -> u32 {
    longest.map_or(tokens, |longest| tokens.min(longest))
}

/// The type of a PDF.
pub const PDF: &str = "application/pdf";

/// A picture or a PDF that the user attached.
#[derive(Clone, PartialEq, Eq)]
pub struct File {
    /// `image/png`, `image/jpeg` or [`PDF`].
    pub mime: &'static str,
    /// What the model is told it is called.
    pub name: String,
    pub bytes: Vec<u8>,
}

impl File {
    /// Its bytes in base64.
    pub fn data(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(&self.bytes)
    }

    /// As a `data:` URL.
    pub fn url(&self) -> String {
        format!("data:{};base64,{}", self.mime, self.data())
    }
}

/// Without what is in it.
impl fmt::Debug for File {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "File({}, {} bytes)", self.mime, self.bytes.len())
    }
}

/// A model's reply.
#[derive(Debug, Clone)]
pub struct Reply {
    /// The reply, which follows the turn's schema.
    pub value: Value,
    /// How long the model took, request to reply.
    pub took: Duration,
    /// Tokens in the prompt, as the server counted them (image included).
    pub prompt_tokens: Option<u64>,
    /// Tokens in the reply.
    pub reply_tokens: Option<u64>,
}

/// What can go wrong asking a model.
#[derive(Debug)]
pub enum Error {
    /// Nothing answers at the server's address: it isn't running, or isn't reachable.
    Unreachable {
        /// The server's address.
        server: String,
    },
    /// The connection failed, or the reply didn't come in time.
    Http(String),
    /// The server answered with an error.
    Server {
        /// The HTTP status.
        status: u16,
        /// What the server said.
        body: String,
    },
    /// The reply isn't what the API promises, or isn't JSON following the schema.
    Reply(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unreachable { server } => write!(
                f,
                "the model server at {server} isn't answering (is llama-server running?)"
            ),
            Error::Http(why) => write!(f, "model server: {why}"),
            Error::Server { status, body } => write!(f, "model server answered {status}: {body}"),
            Error::Reply(why) => write!(f, "unusable model reply: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// A model that takes a turn and replies with JSON following the turn's schema.
pub trait TurnModel: fmt::Debug + Send + Sync {
    /// Asks the model.
    fn turn(&self, turn: &Turn<'_>) -> Result<Reply, Error>;

    /// What this model is and how it gives positions.
    fn profile(&self) -> &Profile;
}

/// How a model gives a position in an image.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Coordinates {
    /// 0 to 1000 across the image, whatever its size: most local models.
    #[default]
    Thousandths,
    /// Pixels of the image as sent: OpenAI's and Anthropic's models, and some local ones.
    Pixels,
}

impl Coordinates {
    pub const ALL: [Coordinates; 2] = [Coordinates::Thousandths, Coordinates::Pixels];

    /// As it is written in the model list and on the command line.
    pub fn as_str(self) -> &'static str {
        match self {
            Coordinates::Thousandths => "thousandths",
            Coordinates::Pixels => "pixels",
        }
    }

    /// The one written `name`.
    pub fn named(name: &str) -> Option<Coordinates> {
        Coordinates::ALL.into_iter().find(|c| c.as_str() == name)
    }
}

/// What differs between models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// The model's name on the server.
    pub model: String,
    /// How it gives positions.
    pub coordinates: Coordinates,
}

impl Profile {
    /// The profile for a model on an ordinary server: as it was tested ([`tested::of`]), else positions in thousandths,
    /// which most local models give even when they are asked for pixels. The models of OpenAI and Anthropic keep to
    /// pixels, also at a service that puts the maker before the model's name, as OpenRouter does. What the person chose,
    /// or a check found, comes before all this (`skyarch_models::positions`).
    pub fn for_model(model: &str) -> Profile {
        if let Some(known) = tested::of(model) {
            return Profile {
                model: model.to_owned(),
                coordinates: known.coordinates,
            };
        }
        let maker = model.split_once('/').map(|(maker, _)| maker);
        if matches!(maker, Some("openai" | "anthropic")) {
            return Profile::in_pixels(model);
        }
        Profile {
            model: model.to_owned(),
            coordinates: Coordinates::Thousandths,
        }
    }

    /// The profile for a model that gives positions in pixels of the image as sent: those at OpenAI's and Anthropic's own
    /// APIs. Asked for thousandths, gpt-6-luna mixes the two.
    pub fn in_pixels(model: &str) -> Profile {
        Profile {
            model: model.to_owned(),
            coordinates: Coordinates::Pixels,
        }
    }

    /// What the model is told of positions in an image of this size.
    pub fn told(&self, width: u32, height: u32) -> String {
        match self.coordinates {
            Coordinates::Thousandths => "Positions are x and y in thousandths of the screenshot's \
                width and height: 0,0 is the top left corner, 1000,1000 the bottom right."
                .to_owned(),
            Coordinates::Pixels => format!(
                "Positions are x and y in pixels of the screenshot, which is {width}x{height}: 0,0 is \
                 the top left corner."
            ),
        }
    }

    /// The largest value a coordinate can take in an image `size` pixels long.
    pub fn coordinate_limit(&self, size: u32) -> u32 {
        match self.coordinates {
            Coordinates::Thousandths => 1000,
            Coordinates::Pixels => size.saturating_sub(1),
        }
    }

    /// A model coordinate as a fraction of the image (0 to 1).
    pub fn fraction(&self, value: f64, size: u32) -> f64 {
        let fraction = match self.coordinates {
            Coordinates::Thousandths => value / 1000.0,
            Coordinates::Pixels => (value + 0.5) / f64::from(size.max(1)),
        };
        fraction.clamp(0.0, 1.0)
    }
}

/// The longest a model turn may take, image included.
pub(crate) const TURN_TIMEOUT: Duration = Duration::from_secs(120);
/// The longest listing the server's models may take.
const DISCOVER_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest the connection may take: the server is on this machine or the local network, so a
/// connection that hasn't come in this time won't.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// An HTTP client with these limits; HTTP errors are read as replies, and so is that a server is elsewhere: what a
/// model is sent goes nowhere but to the address the person gave.
fn agent(global: Duration) -> ureq::Agent {
    made(Some(global), CONNECT_TIMEOUT, None, false)
}

/// An HTTP and HTTPS client: rustls, certificates checked against the system's store.
/// `global` limits a whole request (none for downloads), `connect` the connection, `read` each
/// read (a download that stalls). HTTP errors are read as replies, not returned as errors.
pub fn http_agent(
    global: Option<Duration>,
    connect: Duration,
    read: Option<Duration>,
) -> ureq::Agent {
    made(global, connect, read, true)
}

fn made(
    global: Option<Duration>,
    connect: Duration,
    read: Option<Duration>,
    follows: bool,
) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let mut config = ureq::Agent::config_builder();
    if !follows {
        config = config.max_redirects(0).max_redirects_will_error(false);
    }
    let config = config
        .tls_config(tls)
        .timeout_global(global)
        .timeout_connect(Some(connect))
        .timeout_per_read(read)
        .http_status_as_error(false)
        .user_agent(concat!("skyarch/", env!("CARGO_PKG_VERSION")))
        .build();
    ureq::Agent::with_parts(
        config,
        ureq::unversioned::transport::DefaultConnector::default(),
        Interleaved::default(),
    )
}

/// The system's name lookup, its addresses reordered to alternate between IPv6 and IPv4 (as
/// RFC 8305 asks). ureq tries addresses in turn, each with a shrinking share of the connect
/// time: where one family is routed but goes nowhere, as on some VPNs and WSL, it would
/// otherwise spend the whole share on that family's addresses before trying the other.
#[derive(Debug, Default)]
struct Interleaved(ureq::unversioned::resolver::DefaultResolver);

impl ureq::unversioned::resolver::Resolver for Interleaved {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let found = self.0.resolve(uri, config, timeout)?;
        let mut ordered = self.empty();
        for addr in interleave(found.iter().copied()) {
            ordered.push(addr);
        }
        Ok(ordered)
    }
}

/// Addresses alternating by family, starting with the family of the first, each family keeping
/// its own order.
fn interleave(addrs: impl Iterator<Item = std::net::SocketAddr>) -> Vec<std::net::SocketAddr> {
    let addrs: Vec<std::net::SocketAddr> = addrs.collect();
    let Some(lead) = addrs.first().map(|a| a.is_ipv6()) else {
        return addrs;
    };
    let (first, other): (Vec<std::net::SocketAddr>, Vec<std::net::SocketAddr>) =
        addrs.into_iter().partition(|a| a.is_ipv6() == lead);
    let mut out = Vec::with_capacity(first.len() + other.len());
    let (mut first, mut other) = (first.into_iter(), other.into_iter());
    loop {
        match (first.next(), other.next()) {
            (None, None) => return out,
            (x, y) => out.extend(x.into_iter().chain(y)),
        }
    }
}

/// How a chat server wants a request's limits put.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// `max_tokens` and `temperature: 0`: llama-server, vLLM, Ollama, OpenRouter.
    Compatible,
    /// OpenAI's own API: `max_completion_tokens`, `reasoning_effort`, and the model's own
    /// temperature (its reasoning models take no other).
    OpenAi,
    /// The OpenAI-compatible side of Google's Gemini API, whose addresses have no `/v1`: Google advises to leave
    /// the temperature alone.
    Gemini,
}

impl Style {
    /// The address of `what` (`chat/completions`) at `server`; one that is `bare` has no `/v1`.
    fn address(self, server: &str, bare: bool, what: &str) -> String {
        match self {
            Style::Compatible | Style::OpenAi if !bare => format!("{server}/v1/{what}"),
            _ => format!("{server}/{what}"),
        }
    }
}

/// A client for an OpenAI-compatible chat server.
pub struct ChatClient {
    /// The server's address, for messages.
    server: String,
    url: String,
    profile: Profile,
    agent: ureq::Agent,
    /// An API key, sent as a bearer token.
    key: Option<String>,
    style: Style,
    bare: bool,
    /// The most tokens the model gives, if it is known.
    longest: Option<u32>,
    /// Is told what each request used.
    meter: Option<Meter>,
}

impl fmt::Debug for ChatClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatClient")
            .field("server", &self.server)
            .field("model", &self.profile.model)
            .field("key", &self.key.as_ref().map(|_| "…"))
            .field("style", &self.style)
            .finish()
    }
}

impl ChatClient {
    /// A client for `model` on the server at `base_url` (such as `http://192.168.182.1:8080`).
    pub fn new(base_url: &str, model: &str) -> ChatClient {
        let server = base_url.trim_end_matches('/').to_owned();
        ChatClient {
            url: Style::Compatible.address(&server, false, "chat/completions"),
            server,
            profile: Profile::for_model(model),
            agent: agent(TURN_TIMEOUT),
            key: None,
            style: Style::Compatible,
            bare: false,
            longest: None,
            meter: None,
        }
    }

    /// The same client, sending `key` as a bearer token.
    pub fn with_key(mut self, key: impl Into<String>) -> ChatClient {
        self.key = Some(key.into());
        self
    }

    /// The same client, putting a request's limits as `style` wants. OpenAI's own models give positions in pixels.
    pub fn with_style(mut self, style: Style) -> ChatClient {
        self.style = style;
        if style == Style::OpenAi {
            self.profile.coordinates = Coordinates::Pixels;
        }
        self.url = style.address(&self.server, self.bare, "chat/completions");
        self
    }

    /// The same client, for a model that gives positions so. After [`ChatClient::with_style`], which has a word on it.
    pub fn with_coordinates(mut self, coordinates: Coordinates) -> ChatClient {
        self.profile.coordinates = coordinates;
        self
    }

    /// The same client, for a server whose addresses have no `/v1`.
    pub fn bare(mut self) -> ChatClient {
        self.bare = true;
        let style = self.style;
        self.with_style(style)
    }

    /// The same client, never asking for a longer answer than the model gives.
    pub fn with_longest(mut self, tokens: Option<u64>) -> ChatClient {
        self.longest = tokens.and_then(|tokens| u32::try_from(tokens).ok());
        self
    }

    /// The same client, telling `meter` what each request used.
    pub fn with_meter(mut self, meter: Meter) -> ChatClient {
        self.meter = Some(meter);
        self
    }

    /// A request's answer didn't come whole, or didn't say what it used: if it may be `billed`,
    /// the meter is told that much.
    fn lost(&self, billed: bool) {
        if let Some(meter) = self.meter.as_ref().filter(|_| billed) {
            meter.tell_unknown(&self.profile.model);
        }
    }

    /// The error for a failed request: a server that doesn't take the connection is named as
    /// such, instead of in the HTTP client's words.
    fn failed(&self, error: ureq::Error, timeout: Duration) -> Error {
        use ureq::Timeout;
        match error {
            ureq::Error::ConnectionFailed
            | ureq::Error::HostNotFound
            | ureq::Error::Timeout(Timeout::Connect | Timeout::Resolve) => Error::Unreachable {
                server: self.server.clone(),
            },
            ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                Error::Unreachable {
                    server: self.server.clone(),
                }
            }
            ureq::Error::Timeout(_) => {
                Error::Http(format!("no answer within {} s", timeout.as_secs()))
            }
            other => Error::Http(other.to_string()),
        }
    }

    /// A client for the first model the server at `base_url` lists (`llama-server` serves one).
    pub fn discover(base_url: &str) -> Result<ChatClient, Error> {
        let mut probe = ChatClient::new(base_url, "");
        // Listing the models is quick; a server that takes longer isn't there to use.
        probe.agent = agent(DISCOVER_TIMEOUT);
        let url = format!("{}/v1/models", probe.server);
        let mut response = probe
            .agent
            .get(&url)
            .call()
            .map_err(|e| probe.failed(e, DISCOVER_TIMEOUT))?;
        let status = response.status().as_u16();
        let body: Value = response
            .body_mut()
            .read_json()
            .map_err(|e| probe.failed(e, DISCOVER_TIMEOUT))?;
        if status != 200 {
            return Err(Error::Server {
                status,
                body: body.to_string(),
            });
        }
        let model = body["data"][0]["id"]
            .as_str()
            .ok_or_else(|| Error::Reply(format!("{url} lists no model")))?;
        Ok(ChatClient::new(base_url, model))
    }

    /// The request body for `turn`.
    fn body(&self, turn: &Turn<'_>) -> Value {
        // The image before the text: requests with the same image then share a prefix, which
        // the server keeps in its cache (a new goal on a cached image costs ~20 prompt tokens
        // instead of ~1150), and an image can be sent ahead while the user still speaks.
        let mut content = Vec::new();
        if let Some(png) = turn.image {
            let data = base64::engine::general_purpose::STANDARD.encode(png);
            content.push(json!({
                "type": "image_url",
                "image_url": { "url": format!("data:image/png;base64,{data}") },
            }));
        }
        // The user's after the screenshot, which has a place of its own in the instructions.
        content.extend(turn.files.iter().map(|file| match file.mime {
            PDF => json!({
                "type": "file",
                "file": { "filename": file.name, "file_data": file.url() },
            }),
            _ => json!({ "type": "image_url", "image_url": { "url": file.url() } }),
        }));
        content.push(json!({ "type": "text", "text": turn.text }));
        let mut body = json!({
            "model": self.profile.model,
            "messages": [
                { "role": "system", "content": turn.instructions },
                { "role": "user", "content": content },
            ],
            "response_format": {
                "type": "json_schema",
                "json_schema": { "name": "reply", "strict": true, "schema": turn.schema },
            },
        });
        match self.style {
            Style::Compatible => {
                body["temperature"] = json!(0);
                body["max_tokens"] = json!(within(turn.max_tokens, self.longest));
            }
            Style::OpenAi => {
                body["max_completion_tokens"] = json!(within(turn.hosted_limit(), self.longest));
                if let Some(effort) = turn.effort {
                    body["reasoning_effort"] = json!(effort.as_str());
                }
            }
            Style::Gemini => {
                body["max_tokens"] = json!(within(turn.hosted_limit(), self.longest));
            }
        }
        body
    }
}

/// Whether a request that got no answer had been sent, and so may be billed: it wasn't when the
/// connection never came about, or broke while sending.
fn may_be_billed(error: &ureq::Error) -> bool {
    use std::io::ErrorKind;
    use ureq::Timeout;
    match error {
        ureq::Error::Timeout(limit) => matches!(
            limit,
            Timeout::Global
                | Timeout::PerCall
                | Timeout::PerRead
                | Timeout::RecvResponse
                | Timeout::RecvBody
        ),
        ureq::Error::Io(e) => matches!(
            e.kind(),
            ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::UnexpectedEof
        ),
        ureq::Error::Protocol(_) => true,
        _ => false,
    }
}

impl TurnModel for ChatClient {
    fn turn(&self, turn: &Turn<'_>) -> Result<Reply, Error> {
        let started = Instant::now();
        let mut request = self.agent.post(&self.url);
        if let Some(key) = &self.key {
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        let mut response = request.send_json(self.body(turn)).map_err(|e| {
            self.lost(may_be_billed(&e));
            self.failed(e, TURN_TIMEOUT)
        })?;
        let status = response.status().as_u16();
        let body: Value = response.body_mut().read_json().map_err(|e| {
            self.lost(status == 200);
            self.failed(e, TURN_TIMEOUT)
        })?;
        let took = started.elapsed();
        match (usage::of_chat(&body, &self.profile.model), &self.meter) {
            (Some(used), Some(meter)) => meter.tell(used),
            // An answer that doesn't say what it used.
            _ => self.lost(status == 200),
        }
        if status != 200 {
            return Err(Error::Server {
                status,
                body: body.to_string(),
            });
        }
        let text = body["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| Error::Reply(format!("no message content in {body}")))?;
        let value =
            serde_json::from_str(text).map_err(|e| Error::Reply(format!("{e} in {text:?}")))?;
        Ok(Reply {
            value,
            took,
            prompt_tokens: body["usage"]["prompt_tokens"].as_u64(),
            reply_tokens: body["usage"]["completion_tokens"].as_u64(),
        })
    }

    fn profile(&self) -> &Profile {
        &self.profile
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// What the client `make` gives tells its meter when a server takes its request, answers with
    /// `answer` and closes the connection; None: nothing listens there.
    pub(crate) fn told(
        answer: Option<&'static str>,
        make: impl FnOnce(&str, Meter) -> Box<dyn TurnModel>,
    ) -> Vec<Use> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = answer.map(|answer| {
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut part = [0; 4096];
                // The whole request: its head, and as much body as that says.
                loop {
                    let n = stream.read(&mut part).unwrap();
                    request.extend_from_slice(&part[..n]);
                    let text = String::from_utf8_lossy(&request).to_lowercase();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let length = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|l| l.trim().parse::<usize>().ok());
                        let whole = match length {
                            Some(length) => body.len() >= length,
                            None => body.ends_with("0\r\n\r\n"),
                        };
                        if whole {
                            break;
                        }
                    }
                    assert!(n > 0, "the request was cut off");
                }
                stream.write_all(answer.as_bytes()).unwrap();
            })
        });
        let uses = Arc::new(Mutex::new(Vec::new()));
        let kept = uses.clone();
        let client = make(
            &url,
            Meter::new(move |used| kept.lock().unwrap().push(used)),
        );
        let turn = Turn {
            instructions: "i",
            text: "t".into(),
            image: None,
            files: &[],
            schema: &json!({ "type": "object" }),
            max_tokens: 30,
            effort: None,
        };
        let _ = client.turn(&turn);
        if let Some(server) = server {
            server.join().unwrap();
        }
        let uses = uses.lock().unwrap();
        uses.clone()
    }

    #[test]
    fn a_request_whose_answer_is_lost_counts_as_one_of_unknown_price() {
        let ask = |answer| {
            told(answer, |url, meter| {
                Box::new(ChatClient::new(url, "m").with_meter(meter))
            })
        };
        // No answer, part of one, and one that doesn't say what it used.
        for lost in [
            "",
            "HTTP/1.1 200 OK\r\nContent-Length: 90\r\n\r\n{\"id\"",
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}",
        ] {
            let used = ask(Some(lost));
            assert_eq!(used.len(), 1, "{lost:?}");
            assert!(used[0].is_empty() && used[0].model == "m");
        }
        // One that does, once, though the reply is unusable.
        let told = ask(Some(
            "HTTP/1.1 200 OK\r\nContent-Length: 51\r\n\r\n\
             {\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":1}}",
        ));
        assert_eq!((told.len(), told[0].input), (1, 7));
        // Refused, or never reached.
        let refused = "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 2\r\n\r\n{}";
        assert!(ask(Some(refused)).is_empty());
        assert!(ask(None).is_empty());
    }

    #[test]
    fn a_request_that_takes_too_long_may_be_billed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client =
            ChatClient::new(&format!("http://{}", listener.local_addr().unwrap()), "m");
        client.agent = agent(Duration::from_millis(200));
        let error = client
            .agent
            .post(&client.url)
            .send_json(json!({}))
            .unwrap_err();
        assert!(may_be_billed(&error), "{error:?}");
        assert!(!may_be_billed(&ureq::Error::HostNotFound));
        assert!(!may_be_billed(&ureq::Error::Timeout(
            ureq::Timeout::Connect
        )));
    }

    #[test]
    fn a_server_that_isnt_running_is_named_as_such_quickly() {
        // Nothing listens on port 1. Refused at once, or (where a firewall drops it) given up
        // after the connect limit, not the turn's.
        let started = Instant::now();
        let error = ChatClient::discover("http://127.0.0.1:1/").unwrap_err();
        assert!(started.elapsed() < DISCOVER_TIMEOUT, "{error}");
        assert!(
            matches!(&error, Error::Unreachable { server } if server == "http://127.0.0.1:1"),
            "{error:?}"
        );
        assert!(error.to_string().contains("isn't answering"));
    }

    /// Reaches Hugging Face over HTTPS, its certificate checked against the system's store. Needs
    /// the network: `cargo test -p skyarch-model -- --ignored`.
    #[test]
    #[ignore = "needs the network"]
    fn https_reaches_a_public_server() {
        let mut response = http_agent(Some(Duration::from_secs(20)), Duration::from_secs(5), None)
            .get("https://huggingface.co/api/models/ggml-org/SmolVLM-256M-Instruct-GGUF")
            .call()
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        let body: Value = response.body_mut().read_json().unwrap();
        assert_eq!(body["id"], "ggml-org/SmolVLM-256M-Instruct-GGUF");
    }

    #[test]
    fn openai_takes_its_own_limits() {
        let schema = json!({ "type": "object" });
        let turn = Turn {
            instructions: "i",
            text: "t".into(),
            image: None,
            files: &[],
            schema: &schema,
            max_tokens: 300,
            effort: None,
        };
        let local = ChatClient::new("http://127.0.0.1:8181", "m").body(&turn);
        assert_eq!(
            (local["max_tokens"].clone(), local["temperature"].clone()),
            (json!(300), json!(0))
        );
        let gemini = ChatClient::new("https://gemini.example.com/v1beta/openai", "g")
            .with_style(Style::Gemini);
        let gemini_body = gemini.body(&turn);
        assert_eq!(
            gemini.url,
            "https://gemini.example.com/v1beta/openai/chat/completions"
        );
        assert!(gemini_body.get("temperature").is_none());
        assert!(gemini_body["max_tokens"].as_u64() > Some(0));
        let openai = ChatClient::new("https://api.openai.com", "gpt")
            .with_key("k")
            .with_style(Style::OpenAi)
            .body(&turn);
        assert!(openai.get("temperature").is_none() && openai.get("max_tokens").is_none());
        assert_eq!(openai["max_completion_tokens"], 16_000);
        assert!(!format!("{:?}", ChatClient::new("x", "m").with_key("secret")).contains("secret"));
    }

    #[test]
    fn effort_is_sent_to_openai_only_and_auto_sends_nothing() {
        let schema = json!({ "type": "object" });
        let turn = |effort| Turn {
            instructions: "i",
            text: "t".into(),
            image: None,
            files: &[],
            schema: &schema,
            max_tokens: 300,
            effort,
        };
        let openai =
            ChatClient::new("https://api.openai.com", "gpt-6-luna").with_style(Style::OpenAi);
        assert!(openai.body(&turn(None)).get("reasoning_effort").is_none());
        let body = openai.body(&turn(Some(Effort::High)));
        assert_eq!(body["reasoning_effort"], "high");
        assert_eq!(body["max_completion_tokens"], 16_000);
        // Room for the thinking asked for.
        let body = openai.body(&turn(Some(Effort::XHigh)));
        assert_eq!(body["max_completion_tokens"], 64_000);
        // Other servers have no such parameter in common.
        let local = ChatClient::new("http://127.0.0.1:8181", "m").body(&turn(Some(Effort::High)));
        assert!(local.get("reasoning_effort").is_none());
        assert_eq!(local["max_tokens"], 300);
    }

    #[test]
    fn efforts_are_named_as_written() {
        for effort in Effort::ALL {
            assert_eq!(Effort::named(effort.as_str()), Some(effort));
        }
        assert_eq!(Effort::named("none"), None);
        assert!(Effort::Low < Effort::Max);
    }

    #[test]
    fn addresses_alternate_by_family() {
        let addrs: Vec<std::net::SocketAddr> = [
            "[::1]:443",
            "[::2]:443",
            "[::3]:443",
            "1.1.1.1:443",
            "2.2.2.2:443",
        ]
        .iter()
        .map(|a| a.parse().unwrap())
        .collect();
        let order: Vec<String> = interleave(addrs.into_iter())
            .iter()
            .map(|a| a.to_string())
            .collect();
        assert_eq!(
            order,
            [
                "[::1]:443",
                "1.1.1.1:443",
                "[::2]:443",
                "2.2.2.2:443",
                "[::3]:443"
            ]
        );
    }

    #[test]
    fn profiles_map_coordinates_to_fractions() {
        let local = Profile::for_model("some-model");
        assert_eq!(local.coordinates, Coordinates::Thousandths);
        assert_eq!(local.fraction(500.0, 1280), 0.5);
        assert_eq!(local.fraction(2000.0, 1280), 1.0);
        assert_eq!(local.coordinate_limit(1280), 1000);
        let hosted = Profile::in_pixels("gpt-6-luna");
        assert_eq!(hosted.coordinates, Coordinates::Pixels);
        assert_eq!(hosted.fraction(639.5, 1280), 0.5);
        assert_eq!(hosted.coordinate_limit(1280), 1279);
    }

    #[test]
    fn positions_are_in_thousandths_but_for_the_models_of_openai_and_anthropic() {
        let at = |url: &str, model: &str| ChatClient::new(url, model);
        let given = |client: ChatClient| client.profile().coordinates;
        let local = "http://127.0.0.1:8181";
        // Whatever the file is called, and whoever serves it.
        for model in ["Qwen3VL-8B-Instruct-Q8_0.gguf", "my-own-tune", "qwen/qwen4"] {
            assert_eq!(given(at(local, model)), Coordinates::Thousandths, "{model}");
        }
        let gemini = at("https://gemini.example.com/v1beta/openai", "g").with_style(Style::Gemini);
        assert_eq!(given(gemini), Coordinates::Thousandths);
        let openai = at("https://api.openai.com", "gpt-6-luna").with_style(Style::OpenAi);
        assert_eq!(given(openai), Coordinates::Pixels);
        for model in ["openai/gpt-6-luna", "anthropic/claude-sonnet-5-5"] {
            let elsewhere = at("https://openrouter.ai/api", model);
            assert_eq!(given(elsewhere), Coordinates::Pixels, "{model}");
        }
        // Tested, or told.
        let tested = at(local, "Inkling-2-Mini-UD-Q4_K_M");
        assert_eq!(given(tested), Coordinates::Pixels);
        let told = at(local, "my-own-tune").with_coordinates(Coordinates::Pixels);
        assert_eq!(given(told), Coordinates::Pixels);
    }

    #[test]
    fn requests_carry_the_image_and_the_schema() {
        let client = ChatClient::new("http://localhost:8080/", "m");
        assert_eq!(client.url, "http://localhost:8080/v1/chat/completions");
        let schema = json!({ "type": "object" });
        let picture = File {
            mime: "image/jpeg",
            name: "a.jpg".into(),
            bytes: vec![4, 5, 6],
        };
        let pdf = File {
            mime: PDF,
            name: "a.pdf".into(),
            bytes: vec![1, 2, 3],
        };
        let body = client.body(&Turn {
            instructions: "be brief",
            text: "hi".into(),
            image: Some(&[1, 2, 3]),
            files: &[picture, pdf],
            schema: &schema,
            max_tokens: 50,
            effort: None,
        });
        assert_eq!(body["messages"][0]["content"], "be brief");
        assert_eq!(
            body["messages"][1]["content"][0]["image_url"]["url"],
            "data:image/png;base64,AQID"
        );
        let content = &body["messages"][1]["content"];
        assert_eq!(
            content[1]["image_url"]["url"],
            "data:image/jpeg;base64,BAUG"
        );
        let sent = json!({ "filename": "a.pdf", "file_data": "data:application/pdf;base64,AQID" });
        assert_eq!(content[2], json!({ "type": "file", "file": sent }));
        assert_eq!(content[3]["text"], "hi");
        assert_eq!(body["response_format"]["json_schema"]["schema"], schema);
    }
}
