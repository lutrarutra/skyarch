//! [`ClaudeClient`]: Claude through Anthropic's Messages API, with the official SDK.
//!
//! The SDK is asynchronous and the agent is not, so each client keeps a small current-thread
//! runtime and waits on it. The reply's JSON schema goes in `output_config.format` (structured
//! outputs), so the reply always parses. Screenshots go as sent: the agent's (at most 1280 px a
//! side, about 1,200 image tokens) are within what Claude takes without resizing, so the positions
//! it gives are pixels of the image as sent ([`Coordinates::Pixels`]).

use std::future::IntoFuture;
use std::time::Instant;

use anthropic::types::beta::messages::{
    BetaBase64ImageSourceMediaType, BetaBase64PdfSource, BetaContentBlock, BetaContentBlockParam,
    BetaEffortLevel, BetaFallbacksParam, BetaImageBlockParam, BetaImageBlockParamSource,
    BetaJsonOutputFormat, BetaMessageParam, BetaOutputConfig, BetaRequestDocumentBlock,
    BetaStopReason, MessageCreateParams,
};
use base64::Engine;

use crate::{Effort, Error, File, Meter, PDF, Profile, Reply, TURN_TIMEOUT, Turn, TurnModel};

/// The beta that lets a refused request be answered by another model (server-side fallbacks).
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
/// The models that take `fallbacks: "default"`.
const FALLBACK_MODELS: [&str; 5] = [
    "claude-fable-5-2",
    "claude-fable-5-1",
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-sonnet-5-5",
];

/// A client for a Claude model.
#[derive(Debug)]
pub struct ClaudeClient {
    server: String,
    client: anthropic::Client,
    runtime: tokio::runtime::Runtime,
    profile: Profile,
    /// The most tokens the model gives, if it is known.
    longest: Option<u32>,
    /// Is told what each request used.
    meter: Option<Meter>,
}

impl ClaudeClient {
    /// A client for `model` at `base_url` (`https://api.anthropic.com`), with an API key.
    pub fn new(base_url: &str, model: &str, key: &str) -> Result<ClaudeClient, Error> {
        let server = base_url.trim_end_matches('/').to_owned();
        let client = anthropic::Client::builder()
            .base_url(server.clone())
            .api_key(key)
            .timeout(TURN_TIMEOUT)
            // What it is sent goes nowhere but to the address the person gave.
            .max_redirects(0)
            .build()
            .map_err(|e| Error::Http(format!("Anthropic client: {e}")))?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| Error::Http(format!("Anthropic client runtime: {e}")))?;
        Ok(ClaudeClient {
            server,
            client,
            runtime,
            profile: Profile::in_pixels(model),
            longest: None,
            meter: None,
        })
    }

    /// The same client, telling `meter` what each request used.
    pub fn with_meter(mut self, meter: Meter) -> ClaudeClient {
        self.meter = Some(meter);
        self
    }

    /// The same client, never asking for a longer answer than the model gives.
    pub fn with_longest(mut self, tokens: Option<u64>) -> ClaudeClient {
        self.longest = tokens.and_then(|tokens| u32::try_from(tokens).ok());
        self
    }

    /// The same client, for a model that gives positions so.
    pub fn with_coordinates(mut self, coordinates: crate::Coordinates) -> ClaudeClient {
        self.profile.coordinates = coordinates;
        self
    }

    /// The request for `turn`.
    fn params(&self, turn: &Turn<'_>) -> MessageCreateParams {
        // The image before the text, as for the other servers: requests with the same screenshot
        // share a prefix.
        let mut content: Vec<BetaContentBlockParam> = Vec::new();
        if let Some(png) = turn.image {
            let data = base64::engine::general_purpose::STANDARD.encode(png);
            content.push(
                BetaImageBlockParam::new(BetaImageBlockParamSource::base64(
                    data,
                    BetaBase64ImageSourceMediaType::Png,
                ))
                .into(),
            );
        }
        content.extend(turn.files.iter().map(block));
        content.push(BetaContentBlockParam::text(turn.text.clone()));
        let model = self.profile.model.as_str();
        let mut output =
            BetaOutputConfig::new().format(BetaJsonOutputFormat::new(turn.schema.clone()));
        if let Some(effort) = turn.effort.and_then(level) {
            output = output.effort(effort);
        }
        let mut params = MessageCreateParams::new(
            model,
            [BetaMessageParam::user(content)],
            i64::from(crate::within(turn.hosted_limit(), self.longest)),
        )
        .system(turn.instructions)
        .output_config(output);
        if FALLBACK_MODELS.contains(&model) {
            params = params
                .add_beta(FALLBACK_BETA)
                .fallbacks(BetaFallbacksParam::Default);
        }
        params
    }

    fn failed(&self, error: anthropic::CallError) -> Error {
        match error {
            anthropic::CallError::Api(e) => Error::Server {
                status: e.status().as_u16(),
                body: e.message().unwrap_or_default().to_owned(),
            },
            anthropic::CallError::Timeout(_) => {
                Error::Http(format!("no answer within {} s", TURN_TIMEOUT.as_secs()))
            }
            anthropic::CallError::Connection(_) => Error::Unreachable {
                server: self.server.clone(),
            },
            other => Error::Http(other.to_string()),
        }
    }
}

/// What the user attached, as Claude takes it.
fn block(file: &File) -> BetaContentBlockParam {
    let kind = match file.mime {
        PDF => return BetaRequestDocumentBlock::new(BetaBase64PdfSource::new(file.data())).into(),
        "image/jpeg" => BetaBase64ImageSourceMediaType::Jpeg,
        _ => BetaBase64ImageSourceMediaType::Png,
    };
    BetaImageBlockParam::new(BetaImageBlockParamSource::base64(file.data(), kind)).into()
}

/// `effort` in Anthropic's levels. None: it has no such level.
fn level(effort: Effort) -> Option<BetaEffortLevel> {
    Some(match effort {
        Effort::Minimal => return None,
        Effort::Low => BetaEffortLevel::Low,
        Effort::Medium => BetaEffortLevel::Medium,
        Effort::High => BetaEffortLevel::High,
        Effort::XHigh => BetaEffortLevel::XHigh,
        Effort::Max => BetaEffortLevel::Max,
    })
}

/// Whether a request that failed may have been answered, and so billed, all the same.
fn may_be_billed(error: &anthropic::CallError) -> bool {
    match error {
        anthropic::CallError::Timeout(e) => !e.is_connect(),
        anthropic::CallError::Connection(e) => !e.is_connect(),
        anthropic::CallError::Decode(_) => true,
        _ => false,
    }
}

impl TurnModel for ClaudeClient {
    fn turn(&self, turn: &Turn<'_>) -> Result<Reply, Error> {
        let started = Instant::now();
        let params = self.params(turn);
        let message = self
            .runtime
            .block_on(self.client.beta().messages().create(params).into_future())
            .map_err(|e| {
                if let Some(meter) = self.meter.as_ref().filter(|_| may_be_billed(&e)) {
                    meter.tell_unknown(&self.profile.model);
                }
                self.failed(e)
            })?;
        let took = started.elapsed();
        if let Some(meter) = &self.meter {
            match serde_json::to_value(&message) {
                Ok(message) => crate::usage::of_message(&message)
                    .into_iter()
                    .for_each(|used| meter.tell(used)),
                Err(e) => eprintln!("skyarch: what a Claude request used can't be read: {e}"),
            }
        }
        match message.stop_reason {
            Some(BetaStopReason::Refusal) => {
                return Err(Error::Reply(format!(
                    "Claude declined: {:?}",
                    message.stop_details
                )));
            }
            Some(BetaStopReason::MaxTokens) => {
                return Err(Error::Reply("the reply was cut off at max_tokens".into()));
            }
            _ => {}
        }
        // After a fallback, what came before the `fallback` block was the refusing model's: the
        // answer is the last text.
        let text = message
            .content
            .iter()
            .rev()
            .find_map(|block| match block {
                BetaContentBlock::Text(text) => Some(text.text.as_str()),
                _ => None,
            })
            .ok_or_else(|| Error::Reply("no text in the reply".into()))?;
        let value =
            serde_json::from_str(text).map_err(|e| Error::Reply(format!("{e} in {text:?}")))?;
        Ok(Reply {
            value,
            took,
            prompt_tokens: Some(message.usage.input_tokens as u64),
            reply_tokens: Some(message.usage.output_tokens as u64),
        })
    }

    fn profile(&self) -> &Profile {
        &self.profile
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_request_whose_answer_is_lost_counts_as_one_of_unknown_price() {
        let ask = |answer| {
            crate::tests::told(answer, |url, meter| {
                let mut client = ClaudeClient::new(url, "claude-opus-5-5", "k").unwrap();
                client.client = anthropic::Client::builder()
                    .base_url(url)
                    .api_key("k")
                    .max_retries(0)
                    .build()
                    .unwrap();
                Box::new(client.with_meter(meter))
            })
        };
        // The connection closed without an answer, or part way through it.
        for lost in ["", "HTTP/1.1 200 OK\r\nContent-Length: 90\r\n\r\n{\"id\""] {
            let used = ask(Some(lost));
            assert_eq!(used.len(), 1, "{lost:?}");
            assert!(used[0].is_empty() && used[0].model == "claude-opus-5-5");
        }
        // Refused, or never reached.
        let refused = "HTTP/1.1 400 Bad Request\r\nContent-Length: 2\r\n\r\n{}";
        assert!(ask(Some(refused)).is_empty());
        assert!(ask(None).is_empty());
    }

    #[test]
    fn requests_carry_the_schema_and_ask_for_a_fallback_where_one_exists() {
        let client =
            ClaudeClient::new("https://api.anthropic.com", "claude-opus-5-5", "k").unwrap();
        let schema = json!({ "type": "object", "properties": {}, "additionalProperties": false });
        let file = |mime| File {
            mime,
            name: "x".into(),
            bytes: vec![1, 2, 3],
        };
        let files = [file("image/jpeg"), file(PDF)];
        let turn = Turn {
            instructions: "Be brief.",
            text: "Go".into(),
            image: Some(b"\x89PNG"),
            files: &files,
            schema: &schema,
            max_tokens: 400,
            effort: None,
        };
        let body = serde_json::to_value(client.params(&turn)).unwrap();
        assert_eq!(body["output_config"]["format"]["schema"], schema);
        assert_eq!(body["output_config"]["format"]["type"], "json_schema");
        assert_eq!(body["max_tokens"], 16_000);
        // Auto: the model's own default.
        assert!(body["output_config"].get("effort").is_none());
        let content = &body["messages"][0]["content"];
        assert_eq!(content[0]["source"]["media_type"], "image/png");
        assert_eq!(content[1]["source"]["media_type"], "image/jpeg");
        assert_eq!(content[2]["type"], "document");
        assert_eq!(content[2]["source"]["media_type"], PDF);
        assert_eq!(content[2]["source"]["data"], "AQID");
        assert_eq!(body["fallbacks"], "default");

        let haiku =
            ClaudeClient::new("https://api.anthropic.com", "claude-haiku-5-5", "k").unwrap();
        let body = serde_json::to_value(haiku.params(&turn)).unwrap();
        assert!(body.get("fallbacks").is_none());
        assert_eq!(haiku.profile().coordinates, crate::Coordinates::Pixels);
    }

    #[test]
    fn the_effort_goes_in_the_output_config() {
        let client =
            ClaudeClient::new("https://api.anthropic.com", "claude-opus-5-6", "k").unwrap();
        let schema = json!({ "type": "object", "properties": {}, "additionalProperties": false });
        let body = |effort| {
            let turn = Turn {
                instructions: "i",
                text: "t".into(),
                image: None,
                files: &[],
                schema: &schema,
                max_tokens: 400,
                effort: Some(effort),
            };
            serde_json::to_value(client.params(&turn)).unwrap()
        };
        for effort in [Effort::Low, Effort::Medium, Effort::High] {
            assert_eq!(body(effort)["output_config"]["effort"], effort.as_str());
            assert_eq!(body(effort)["max_tokens"], 16_000);
        }
        for effort in [Effort::XHigh, Effort::Max] {
            assert_eq!(body(effort)["output_config"]["effort"], effort.as_str());
            assert_eq!(body(effort)["max_tokens"], 64_000);
        }
        assert_eq!(
            body(Effort::Max)["output_config"]["format"]["type"],
            "json_schema"
        );
        assert!(
            body(Effort::Minimal)["output_config"]
                .get("effort")
                .is_none()
        );
    }
}
