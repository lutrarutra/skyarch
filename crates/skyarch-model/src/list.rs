//! What a service tells of its models: its list, by its maker's documents. Asking for it costs nothing.
//!
//! - Anthropic: <https://platform.claude.com/docs/en/api/models/list>.
//! - OpenAI: <https://developers.openai.com/api/reference/resources/models/methods/list>, which tells names alone.
//! - Gemini: <https://ai.google.dev/api/models>.
//! - OpenRouter: <https://openrouter.ai/docs/guides/overview/models> and its `openapi.json`. Its list is for
//!   everybody, so the key is tried at `/key`.
//! - llama-server: <https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md>.
//! - vLLM: `ModelCard` in `vllm/entrypoints/serve/engine/protocol.py`.
//! - LM Studio: <https://lmstudio.ai/docs/developer/rest/list>, beside its list like OpenAI's.
//!
//! What a service doesn't say isn't known ([`About`]): nothing is guessed from a name. No redirect is followed, as
//! the key would go along.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How a model is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Speaks {
    /// Anthropic's Messages.
    Messages,
    /// OpenAI's Responses.
    Responses,
    /// OpenAI's Chat Completions, which many others offer.
    Chat,
    /// Google's `generateContent`.
    Gemini,
}

/// What a service tells of a model; None: it doesn't say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct About {
    /// The tokens it can have before it, those of its answer among them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
    /// The most tokens of an answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub longest: Option<u64>,
    /// Whether it writes text: one that only makes pictures, speech or numbers doesn't.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chats: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pictures: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdf: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    /// The efforts it takes, as the service writes them, least first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<Price>,
    /// The day it ends (`2027-06-01`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    /// How it can be asked, where that isn't the same for all of the service's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaks: Option<Vec<Speaks>>,
}

/// In millionths of a dollar for a million tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Price {
    pub input: u64,
    pub output: u64,
}

/// A model that a server offers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offered {
    pub id: String,
    /// What the server calls it for people, where it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub about: About,
}

impl Offered {
    pub(crate) fn new(id: &str, title: Option<&str>) -> Offered {
        let title = title.map(str::trim).filter(|t| !t.is_empty() && *t != id);
        Offered {
            id: id.to_owned(),
            title: title.map(str::to_owned),
            about: About::default(),
        }
    }
}

/// Whose list it is like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Like {
    Anthropic,
    OpenAi,
    Gemini,
    OpenRouter,
}

/// Where a list is, and what is known of the service.
#[derive(Debug, Clone, Copy)]
pub struct At<'a> {
    pub like: Like,
    /// Without `/v1`.
    pub url: &'a str,
    /// Its addresses have no `/v1`.
    pub bare: bool,
    pub key: Option<&'a str>,
    /// What it is isn't known: it may be asked what else it has.
    pub unknown: bool,
}

/// What a service said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    /// In the order of the service, but the newest first where it only tells when each was made.
    pub models: Vec<Offered>,
    /// How else it said it can be asked, of one that isn't known.
    pub speaks: Vec<Speaks>,
}

/// Why there is no list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unlisted {
    /// It refuses the key.
    KeyRefused,
    /// It takes nobody without a key.
    KeyWanted,
    /// Nothing answers there.
    NoAnswer,
    /// It isn't who the address says, or nobody vouches for it.
    Certificate,
    /// It says to ask another address, perhaps of this host.
    Elsewhere(Option<String>),
    /// It answers, and has no list there.
    NoList,
    /// It can't now.
    Failed(u16),
}

/// How long one answer may take: OpenRouter's list is 3 MB.
const WITHIN: Duration = Duration::from_secs(20);
const CONNECTS_WITHIN: Duration = Duration::from_secs(5);
/// The most pages of a list.
const PAGES: usize = 20;
/// The largest answer.
const LARGEST: u64 = 32 << 20;

struct Asker<'a> {
    agent: ureq::Agent,
    at: At<'a>,
}

struct Answer {
    status: u16,
    allow: Option<String>,
    elsewhere: Option<String>,
    body: Vec<u8>,
}

impl Asker<'_> {
    fn ask(&self, url: &str) -> Result<Answer, Unlisted> {
        let mut request = self.agent.get(url);
        if self.at.like == Like::Anthropic {
            request = request.header("anthropic-version", anthropic::Client::API_VERSION);
        }
        if let Some(key) = self.at.key {
            request = match self.at.like {
                Like::Anthropic => request.header("x-api-key", key),
                Like::Gemini => request.header("x-goog-api-key", key),
                Like::OpenAi | Like::OpenRouter => {
                    request.header("Authorization", format!("Bearer {key}"))
                }
            };
        }
        let mut response = request.call().map_err(|e| why(&e))?;
        let of = |name: &str| {
            let value = response.headers().get(name)?.to_str().ok()?;
            Some(value.to_owned())
        };
        let (allow, elsewhere) = (of("allow"), of("location"));
        let status = response.status().as_u16();
        let body = response.body_mut().with_config().limit(LARGEST);
        let body = body.read_to_vec().map_err(|_| Unlisted::NoAnswer)?;
        Ok(Answer {
            status,
            allow,
            elsewhere,
            body,
        })
    }

    /// The JSON at `url`.
    fn json(&self, url: &str) -> Result<Value, Unlisted> {
        let answer = self.ask(url)?;
        // Google's word for a wrong key.
        let is_key = |body: &[u8]| body.windows(15).any(|at| at == b"API_KEY_INVALID");
        match answer.status {
            200 => serde_json::from_slice(&answer.body).map_err(|_| Unlisted::NoList),
            300..400 => Err(Unlisted::Elsewhere(
                answer
                    .elsewhere
                    .as_deref()
                    .and_then(host)
                    .map(str::to_owned),
            )),
            401 | 403 => Err(self.refused()),
            400 if is_key(&answer.body) => Err(self.refused()),
            400 | 404 | 405 | 410 | 501 => Err(Unlisted::NoList),
            status => Err(Unlisted::Failed(status)),
        }
    }

    fn refused(&self) -> Unlisted {
        match self.at.key {
            Some(_) => Unlisted::KeyRefused,
            None => Unlisted::KeyWanted,
        }
    }

    /// `{url}/v1/{what}`.
    fn v1(&self, what: &str) -> String {
        let v1 = if self.at.bare { "" } else { "/v1" };
        format!("{}{v1}/{what}", self.at.url)
    }

    fn anthropic(&self) -> Result<Vec<Offered>, Unlisted> {
        let mut all = Vec::new();
        let mut after = String::new();
        for _ in 0..PAGES {
            let page = self.json(&self.v1(&format!("models?limit=1000{after}")))?;
            all.extend(models(&page["data"], of_anthropic)?);
            let Some(last) = page["last_id"]
                .as_str()
                .filter(|_| page["has_more"] == true)
            else {
                break;
            };
            after = format!("&after_id={}", encoded(last));
        }
        Ok(all)
    }

    fn gemini(&self) -> Result<Vec<Offered>, Unlisted> {
        let mut all = Vec::new();
        let mut from = String::new();
        for _ in 0..PAGES {
            let page = self.json(&format!(
                "{}/v1beta/models?pageSize=1000{from}",
                self.at.url
            ))?;
            all.extend(models(&page["models"], of_gemini)?);
            let next = page["nextPageToken"].as_str();
            let Some(next) = next.filter(|token| !token.is_empty()) else {
                break;
            };
            from = format!("&pageToken={}", encoded(next));
        }
        Ok(all)
    }

    fn openrouter(&self) -> Result<Vec<Offered>, Unlisted> {
        self.json(&self.v1("key"))?;
        // Those that write text, the most used first.
        let listed = self.json(&self.v1("models?sort=top-weekly"))?;
        models(&listed["data"], of_openai)
    }

    fn openai(&self) -> Result<Listing, Unlisted> {
        let listed = self.json(&self.v1("models"))?;
        let mut found = models(&listed["data"], of_openai)?;
        let all = listed["data"].as_array().into_iter().flatten();
        let made: Vec<u64> = all.filter_map(|m| m["created"].as_u64()).collect();
        let of = |who: &str| listed["data"][0]["owned_by"] == who;
        // vLLM and llama-server say when they were asked, and Ollama when it was fetched.
        if !self.at.unknown && made.len() == found.len() {
            let mut dated: Vec<_> = made.into_iter().zip(found).collect();
            dated.sort_by_key(|(made, _)| std::cmp::Reverse(*made));
            found = dated.into_iter().map(|(_, one)| one).collect();
        }
        let mut speaks = Vec::new();
        if self.at.unknown {
            let untold = |one: &Offered| one.about.window.is_none();
            if of("llamacpp") {
                if let [one] = found.as_mut_slice()
                    && untold(one)
                {
                    self.props(one);
                }
            } else if found.iter().all(untold) {
                self.lm_studio(&mut found);
            }
            for (what, how) in [
                ("responses", Speaks::Responses),
                ("messages", Speaks::Messages),
            ] {
                if self.takes(what) {
                    speaks.push(how);
                }
            }
        }
        Ok(Listing {
            models: found,
            speaks,
        })
    }

    /// Whether requests can be sent to `what`, as the service says: one to read it is answered with 405 and what
    /// it takes instead (RFC 9110, 15.5.6). Another answer says nothing.
    fn takes(&self, what: &str) -> bool {
        self.ask(&self.v1(what)).is_ok_and(|answer| {
            let allow = answer.allow.unwrap_or_default();
            let post = |method: &str| method.trim().eq_ignore_ascii_case("post");
            answer.status == 405 && allow.split(',').any(post)
        })
    }

    /// The one model of a llama-server that serves no others.
    fn props(&self, one: &mut Offered) {
        let Ok(props) = self.json(&format!("{}/props", self.at.url)) else {
            return;
        };
        one.about.window = count(&props["default_generation_settings"]["n_ctx"]);
        if let Some(sees) = props["modalities"]["vision"].as_bool() {
            one.about.pictures = Some(sees);
        }
    }

    /// What LM Studio says of its models in its own list, if it is one.
    fn lm_studio(&self, found: &mut [Offered]) {
        let Ok(own) = self.json(&format!("{}/api/v1/models", self.at.url)) else {
            return;
        };
        for one in own["models"].as_array().into_iter().flatten() {
            let Some(key) = one["key"].as_str() else {
                continue;
            };
            let loaded = &one["loaded_instances"][0];
            let its = |model: &&mut Offered| model.id == key || loaded["id"] == model.id.as_str();
            let Some(model) = found.iter_mut().find(its) else {
                continue;
            };
            model.title = Offered::new(&model.id, one["display_name"].as_str()).title;
            let about = &mut model.about;
            // What it could have at the most says nothing of what it gets when it is loaded.
            about.window = count(&loaded["config"]["context_length"]);
            about.chats = one["type"].as_str().map(|kind| kind == "llm");
            let can = &one["capabilities"];
            about.pictures = can["vision"].as_bool();
            about.tools = can["trained_for_tool_use"].as_bool();
            about.reasoning = can["reasoning"].is_object().then_some(true);
        }
    }
}

/// The list at `at`. Every request of it goes to that host.
pub fn list(at: At<'_>) -> Result<Listing, Unlisted> {
    let at = At {
        url: at.url.trim_end_matches('/'),
        ..at
    };
    let asker = Asker {
        agent: crate::made(Some(WITHIN), CONNECTS_WITHIN, None, false),
        at,
    };
    let models = match at.like {
        Like::Anthropic => asker.anthropic()?,
        Like::Gemini => asker.gemini()?,
        Like::OpenRouter => asker.openrouter()?,
        Like::OpenAi => return asker.openai(),
    };
    Ok(Listing {
        models,
        speaks: Vec::new(),
    })
}

fn why(error: &ureq::Error) -> Unlisted {
    match error {
        ureq::Error::Rustls(_) | ureq::Error::Tls(_) => Unlisted::Certificate,
        // As its connector passes it on.
        ureq::Error::Io(e)
            if e.get_ref()
                .is_some_and(|e| e.to_string().contains("certificate")) =>
        {
            Unlisted::Certificate
        }
        _ => Unlisted::NoAnswer,
    }
}

/// The host of `https://host/path`.
fn host(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    let fine = |c: char| c.is_ascii_alphanumeric() || ".-:[]".contains(c);
    (!host.is_empty() && host.chars().all(fine)).then_some(host)
}

fn encoded(text: &str) -> String {
    let mut all = String::new();
    for byte in text.bytes() {
        match byte {
            b if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) => all.push(char::from(b)),
            b => all += &format!("%{b:02X}"),
        }
    }
    all
}

fn models(listed: &Value, read: fn(&Value) -> Option<Offered>) -> Result<Vec<Offered>, Unlisted> {
    let listed = listed.as_array().ok_or(Unlisted::NoList)?;
    let mut all: Vec<Offered> = Vec::new();
    for one in listed.iter().filter_map(read) {
        if !one.id.is_empty() && !all.iter().any(|other| other.id == one.id) {
            all.push(one);
        }
    }
    Ok(all)
}

/// A number of tokens; 0 says nothing.
fn count(value: &Value) -> Option<u64> {
    value.as_u64().filter(|count| *count > 0)
}

/// The day of a date (`2027-06-01T00:00:00Z`).
fn day(value: &Value) -> Option<String> {
    let day = value.as_str()?.get(..10)?;
    let fine = day.bytes().enumerate().all(|(at, b)| match at {
        4 | 7 => b == b'-',
        _ => b.is_ascii_digit(),
    });
    fine.then(|| day.to_owned())
}

/// The strings in `value`; None: it is no list.
fn strings(value: &Value) -> Option<Vec<&str>> {
    Some(value.as_array()?.iter().filter_map(Value::as_str).collect())
}

/// Millionths of a dollar for a million tokens, of dollars for one (`0.00003`). Less than none is OpenRouter's way
/// to say that there is no fixed price.
fn price(value: &Value) -> Option<u64> {
    let dollars: f64 = value.as_str()?.parse().ok()?;
    (0.0..1.0)
        .contains(&dollars)
        .then(|| (dollars * 1e12).round() as u64)
}

fn of_anthropic(model: &Value) -> Option<Offered> {
    let mut one = Offered::new(model["id"].as_str()?, model["display_name"].as_str());
    let can = &model["capabilities"];
    let supported = |what: &str| can[what]["supported"].as_bool();
    let levels = ["low", "medium", "high", "xhigh", "max"];
    let efforts = supported("effort").map(|_| {
        let its = |level: &&&str| can["effort"][**level]["supported"] == true;
        levels.iter().filter(its).map(|&l| l.to_owned()).collect()
    });
    one.about = About {
        window: count(&model["max_input_tokens"]),
        longest: count(&model["max_tokens"]),
        pictures: supported("image_input"),
        pdf: supported("pdf_input"),
        reasoning: supported("thinking"),
        efforts,
        until: day(&model["retires_at"]),
        ..About::default()
    };
    Some(one)
}

fn of_gemini(model: &Value) -> Option<Offered> {
    let name = model["name"].as_str()?;
    let id = name.strip_prefix("models/").unwrap_or(name);
    let mut one = Offered::new(id, model["displayName"].as_str());
    let methods = strings(&model["supportedGenerationMethods"]);
    one.about = About {
        window: count(&model["inputTokenLimit"]),
        longest: count(&model["outputTokenLimit"]),
        chats: methods.map(|methods| methods.contains(&"generateContent")),
        reasoning: model["thinking"].as_bool(),
        ..About::default()
    };
    Some(one)
}

/// One of OpenAI's list, or of one like it with more in it: OpenRouter's, llama-server's, vLLM's.
fn of_openai(model: &Value) -> Option<Offered> {
    let title = model["display_name"].as_str().or(model["name"].as_str());
    let mut one = Offered::new(model["id"].as_str()?, title);
    let (made_of, top) = (&model["architecture"], &model["top_provider"]);
    let takes = strings(&model["supported_parameters"]);
    let takes = |what: &str| takes.as_ref().map(|all| all.contains(&what));
    let reasons = &model["reasoning"];
    let efforts = strings(&reasons["supported_efforts"]).map(|all| {
        // The most comes first there; none is no effort.
        let levels = all.into_iter().rev().filter(|level| *level != "none");
        levels.map(str::to_owned).collect()
    });
    let writes = strings(&made_of["output_modalities"]).map(|all| all.contains(&"text"));
    let paths = strings(&model["endpoints"]).map(|paths| {
        let ways = [
            ("/chat/completions", Speaks::Chat),
            ("/responses", Speaks::Responses),
            ("/messages", Speaks::Messages),
        ];
        let its = |(end, _): &(&str, Speaks)| paths.iter().any(|path| path.ends_with(end));
        ways.into_iter().filter(its).map(|(_, how)| how).collect()
    });
    one.about = About {
        window: count(&top["context_length"])
            .or(count(&model["context_length"]))
            .or(count(&model["max_model_len"])),
        longest: count(&top["max_completion_tokens"]),
        // llama-server says "text" also where it doesn't know.
        chats: writes.filter(|writes| !writes || model["owned_by"].is_null()),
        pictures: strings(&made_of["input_modalities"]).map(|all| all.contains(&"image")),
        pdf: None,
        tools: takes("tools"),
        reasoning: match reasons.is_object() {
            true => Some(true),
            false => takes("reasoning"),
        },
        efforts,
        price: price(&model["pricing"]["prompt"])
            .zip(price(&model["pricing"]["completion"]))
            .map(|(input, output)| Price { input, output }),
        until: day(&model["expiration_date"]).or(day(&model["shutdown_date"])),
        speaks: paths,
    };
    Some(one)
}

#[cfg(test)]
mod tests;
