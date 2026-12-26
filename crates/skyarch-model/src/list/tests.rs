//! Against stand-ins that answer as the services' documents say.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use super::*;

/// Paths with their query, and the status, a header and the body of the answer.
type Answers = &'static [(&'static str, u16, &'static str, &'static str)];

/// A service on this computer that has `answers` alone for whoever has `key`, and what it was asked.
fn service(key: Option<&'static str>, answers: Answers) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let kept = asked.clone();
    thread::spawn(move || {
        for client in listener.incoming() {
            let mut client = client.unwrap();
            let mut got = Vec::new();
            let mut part = [0; 4096];
            while !got.ends_with(b"\r\n\r\n") {
                match client.read(&mut part) {
                    Ok(n @ 1..) => got.extend_from_slice(&part[..n]),
                    _ => break,
                }
            }
            let got = String::from_utf8(got).unwrap();
            let path = got.split(' ').nth(1).unwrap_or_default().to_owned();
            kept.lock().unwrap().push(path.clone());
            let let_in = key.is_none_or(|key| {
                let end = format!(" {key}\r\n");
                got.contains(&end)
            });
            let found = answers.iter().find(|(at, ..)| *at == path);
            let (status, header, body) = match found {
                _ if !let_in => (401, "", r#"{"error":{"message":"Invalid API Key"}}"#),
                Some((_, status, header, body)) => (*status, *header, *body),
                None => (404, "", r#"{"detail":"Not Found"}"#),
            };
            let head = format!(
                "HTTP/1.1 {status} X\r\n{header}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = client.write_all(format!("{head}{body}").as_bytes());
        }
    });
    (url, asked)
}

fn at<'a>(like: Like, url: &'a str, key: Option<&'a str>) -> At<'a> {
    At {
        like,
        url,
        bare: false,
        key,
        unknown: like == Like::OpenAi,
    }
}

const NOTHING: About = About {
    window: None,
    longest: None,
    chats: None,
    pictures: None,
    pdf: None,
    tools: None,
    reasoning: None,
    efforts: None,
    price: None,
    until: None,
    speaks: None,
};

#[test]
fn anthropics_list_tells_what_a_model_can() {
    const FIRST: &str = r#"{"data": [{"id": "claude-opus-5-5", "display_name": "Claude Opus 5.5",
        "capabilities": {"image_input": {"supported": true}, "pdf_input": {"supported": true},
          "effort": {"supported": true, "low": {"supported": true}, "medium": {"supported": true},
            "high": {"supported": true}, "max": {"supported": true}, "xhigh": {"supported": false}},
          "thinking": {"supported": true}},
        "created_at": "2026-09-21T00:00:00Z", "lifecycle": "active", "line": "opus",
        "max_input_tokens": 1000000, "max_tokens": 128000, "retires_at": null, "type": "model"}],
        "first_id": "claude-opus-5-5", "has_more": true, "last_id": "claude-opus-5-5"}"#;
    const SECOND: &str = r#"{"data": [{"id": "claude-old", "display_name": "claude-old",
        "capabilities": null, "max_input_tokens": 0, "max_tokens": null,
        "retires_at": "2027-02-01T00:00:00Z", "type": "model"}],
        "has_more": false, "last_id": "claude-old"}"#;
    let (url, _) = service(
        Some("made-up"),
        &[
            ("/v1/models?limit=1000", 200, "", FIRST),
            (
                "/v1/models?limit=1000&after_id=claude-opus-5-5",
                200,
                "",
                SECOND,
            ),
        ],
    );
    let listed = list(at(Like::Anthropic, &url, Some("made-up"))).unwrap();
    let [opus, old] = listed.models.as_slice() else {
        panic!("{listed:?}");
    };
    assert_eq!(opus.title.as_deref(), Some("Claude Opus 5.5"));
    let levels = ["low", "medium", "high", "max"].map(str::to_owned);
    assert_eq!(
        opus.about,
        About {
            window: Some(1_000_000),
            longest: Some(128_000),
            pictures: Some(true),
            pdf: Some(true),
            reasoning: Some(true),
            efforts: Some(levels.to_vec()),
            ..NOTHING
        }
    );
    // Nothing is said of that one but its end.
    let until = Some("2027-02-01".to_owned());
    assert_eq!(
        (&old.title, &old.about),
        (&None, &About { until, ..NOTHING })
    );
    let refused = list(at(Like::Anthropic, &url, Some("wrong")));
    assert_eq!(refused, Err(Unlisted::KeyRefused));
}

#[test]
fn openais_list_tells_names_alone_and_the_newest_comes_first() {
    const LIST: &str = r#"{"object": "list", "data": [
        {"id": "older", "object": "model", "created": 1686935002, "owned_by": "openai", "shutdown_date": null},
        {"id": "newer", "object": "model", "created": 1786935002, "owned_by": "openai", "shutdown_date": null}]}"#;
    let (url, asked) = service(Some("made-up"), &[("/v1/models", 200, "", LIST)]);
    let known = At {
        unknown: false,
        ..at(Like::OpenAi, &url, Some("made-up"))
    };
    let listed = list(known).unwrap();
    let ids: Vec<&str> = listed.models.iter().map(|one| one.id.as_str()).collect();
    assert_eq!(ids, ["newer", "older"]);
    assert!(listed.models.iter().all(|one| one.about == NOTHING));
    // It isn't asked what else it has.
    assert_eq!(*asked.lock().unwrap(), ["/v1/models"]);
}

#[test]
fn geminis_own_list_has_the_sizes() {
    const FIRST: &str = r#"{"models": [{"name": "models/gemini-x", "displayName": "Gemini X",
        "inputTokenLimit": 1048576, "outputTokenLimit": 65536, "thinking": true,
        "supportedGenerationMethods": ["generateContent", "countTokens"]}], "nextPageToken": "a/b="}"#;
    const SECOND: &str = r#"{"models": [{"name": "models/embedding-x",
        "supportedGenerationMethods": ["embedContent"]}]}"#;
    let (url, _) = service(
        Some("made-up"),
        &[
            ("/v1beta/models?pageSize=1000", 200, "", FIRST),
            (
                "/v1beta/models?pageSize=1000&pageToken=a%2Fb%3D",
                200,
                "",
                SECOND,
            ),
        ],
    );
    let listed = list(at(Like::Gemini, &url, Some("made-up"))).unwrap();
    assert_eq!(listed.models[0].id, "gemini-x");
    let about = &listed.models[0].about;
    assert_eq!(
        (about.window, about.longest),
        (Some(1_048_576), Some(65_536))
    );
    // It doesn't say whether it sees pictures.
    assert_eq!((about.chats, about.pictures), (Some(true), None));
    assert_eq!(listed.models[1].about.chats, Some(false));

    const WRONG: &str = r#"{"error": {"code": 400, "message": "API key not valid.",
        "status": "INVALID_ARGUMENT", "details": [{"reason": "API_KEY_INVALID"}]}}"#;
    let (url, _) = service(None, &[("/v1beta/models?pageSize=1000", 400, "", WRONG)]);
    let refused = list(at(Like::Gemini, &url, Some("made-up")));
    assert_eq!(refused, Err(Unlisted::KeyRefused));
}

#[test]
fn openrouter_says_the_most_and_its_key_is_tried_elsewhere() {
    const LIST: &str = r#"{"data": [
        {"id": "maker/sees", "name": "Maker: Sees", "context_length": 400000, "created": 1692901234,
         "architecture": {"modality": "text+image->text", "input_modalities": ["text", "image"],
           "output_modalities": ["text"], "tokenizer": "GPT", "instruct_type": null},
         "pricing": {"prompt": "0.00003", "completion": "0.0000004", "request": "0"},
         "reasoning": {"mandatory": false, "supported_efforts": ["high", "medium", "low", "none"]},
         "endpoints": ["/api/v1/chat/completions", "/api/v1/responses"],
         "top_provider": {"context_length": 200000, "is_moderated": true, "max_completion_tokens": 32000},
         "supported_parameters": ["tools", "reasoning", "max_tokens"], "expiration_date": "2027-06-01"},
        {"id": "maker/router", "name": "Router", "context_length": 8192,
         "architecture": {"modality": "text->text", "input_modalities": ["text"],
           "output_modalities": ["text"]},
         "pricing": {"prompt": "-1", "completion": "-1"}, "top_provider": {"is_moderated": false},
         "supported_parameters": ["max_tokens"], "expiration_date": null}],
        "total_count": 2, "links": {"next": null}}"#;
    let (url, _) = service(
        Some("made-up"),
        &[
            ("/v1/key", 200, "", r#"{"data": {"label": "x"}}"#),
            ("/v1/models?sort=top-weekly", 200, "", LIST),
        ],
    );
    let listed = list(at(Like::OpenRouter, &url, Some("made-up"))).unwrap();
    assert_eq!(
        listed.models[0].about,
        About {
            window: Some(200_000),
            longest: Some(32_000),
            chats: Some(true),
            pictures: Some(true),
            pdf: None,
            tools: Some(true),
            reasoning: Some(true),
            efforts: Some(["low", "medium", "high"].map(str::to_owned).to_vec()),
            price: Some(Price {
                input: 30_000_000,
                output: 400_000
            }),
            until: Some("2027-06-01".into()),
            speaks: Some(vec![Speaks::Chat, Speaks::Responses]),
        }
    );
    let router = &listed.models[1].about;
    assert_eq!((router.window, router.price), (Some(8192), None));
    assert_eq!((router.pictures, router.tools), (Some(false), Some(false)));
    let refused = list(at(Like::OpenRouter, &url, Some("wrong")));
    assert_eq!(refused, Err(Unlisted::KeyRefused));
}

const LLAMA: &str = r#"{"object": "list", "data": [{"id": "qwen", "object": "model",
    "architecture": {"input_modalities": ["text", "image"], "output_modalities": ["text"]},
    "created": 1735142223, "owned_by": "llamacpp",
    "meta": {"n_ctx_train": 131072, "size": 4912898304}}]}"#;

#[test]
fn a_llama_servers_window_is_what_it_was_started_with() {
    const PROPS: &str = r#"{"default_generation_settings": {"n_ctx": 16384}, "total_slots": 1,
        "chat_template_caps": {}, "modalities": {"vision": true}}"#;
    let (url, _) = service(
        None,
        &[("/v1/models", 200, "", LLAMA), ("/props", 200, "", PROPS)],
    );
    let listed = list(at(Like::OpenAi, &url, None)).unwrap();
    let about = &listed.models[0].about;
    assert_eq!((about.window, about.pictures), (Some(16_384), Some(true)));
    // "text" is also what it says where it doesn't know.
    assert_eq!((about.chats, about.tools), (None, None));
    assert_eq!(listed.speaks, []);
    // The router says it in its list.
    const ROUTER: &str = r#"{"data": [{"id": "a", "owned_by": "llamacpp", "context_length": 16384,
        "status": {"value": "unloaded"},
        "architecture": {"input_modalities": ["text"], "output_modalities": ["decisions"]}}]}"#;
    let (url, asked) = service(None, &[("/v1/models", 200, "", ROUTER)]);
    let about = &list(at(Like::OpenAi, &url, None)).unwrap().models[0].about;
    assert_eq!((about.window, about.chats), (Some(16_384), Some(false)));
    assert!(!asked.lock().unwrap().contains(&"/props".to_owned()));
}

#[test]
fn what_a_vllm_takes_it_says_without_being_asked_anything_paid() {
    const LIST: &str = r#"{"object": "list", "data": [{"id": "org/model", "object": "model",
        "created": 1735142223, "owned_by": "vllm", "root": "org/model", "parent": null,
        "max_model_len": 32768, "permission": []}]}"#;
    let not_read = r#"{"detail":"Method Not Allowed"}"#;
    let (url, _) = service(
        Some("made-up"),
        Box::leak(Box::new([
            ("/v1/models", 200, "", LIST),
            ("/v1/responses", 405, "Allow: POST\r\n", not_read),
            // Not whether it takes one.
            ("/v1/messages", 405, "", not_read),
        ])),
    );
    let listed = list(at(Like::OpenAi, &url, Some("made-up"))).unwrap();
    assert_eq!(listed.models[0].about.window, Some(32_768));
    assert_eq!(listed.speaks, [Speaks::Responses]);
    let wanted = list(at(Like::OpenAi, &url, None));
    assert_eq!(wanted, Err(Unlisted::KeyWanted));
}

#[test]
fn lm_studio_has_a_list_of_its_own_beside() {
    const LIST: &str = r#"{"object": "list", "data": [
        {"id": "google/gemma", "object": "model", "owned_by": "organization_owner"},
        {"id": "resting", "object": "model", "owned_by": "organization_owner"},
        {"id": "embed", "object": "model", "owned_by": "organization_owner"}]}"#;
    const OWN: &str = r#"{"models": [
        {"type": "llm", "key": "google/gemma", "display_name": "Gemma",
         "loaded_instances": [{"id": "google/gemma", "config": {"context_length": 4096}}],
         "max_context_length": 262144,
         "capabilities": {"vision": true, "trained_for_tool_use": true,
           "reasoning": {"allowed_options": ["off", "on"], "default": "on"}}},
        {"type": "llm", "key": "resting", "display_name": "Resting", "loaded_instances": [],
         "max_context_length": 131072, "capabilities": {"vision": false, "trained_for_tool_use": false}},
        {"type": "embedding", "key": "embed", "display_name": "Embed", "loaded_instances": [],
         "max_context_length": 2048}]}"#;
    let (url, _) = service(
        None,
        &[
            ("/v1/models", 200, "", LIST),
            ("/api/v1/models", 200, "", OWN),
        ],
    );
    let listed = list(at(Like::OpenAi, &url, None)).unwrap();
    let [gemma, resting, embed] = listed.models.as_slice() else {
        panic!("{listed:?}");
    };
    assert_eq!(gemma.title.as_deref(), Some("Gemma"));
    let about = &gemma.about;
    assert_eq!(
        (about.window, about.pictures, about.tools, about.reasoning),
        (Some(4096), Some(true), Some(true), Some(true))
    );
    // It could have so much; how much it gets is known once it is loaded.
    assert_eq!(
        (resting.about.window, resting.about.tools),
        (None, Some(false))
    );
    assert_eq!(embed.about.chats, Some(false));
}

#[test]
fn a_service_without_v1_is_asked_where_it_is() {
    let list_of = r#"{"data": [{"id": "m"}]}"#;
    let (url, _) = service(
        None,
        Box::leak(Box::new([("/v4/models", 200, "", list_of)])),
    );
    let url = format!("{url}/v4/");
    assert_eq!(list(at(Like::OpenAi, &url, None)), Err(Unlisted::NoList));
    let bare = At {
        bare: true,
        ..at(Like::OpenAi, &url, None)
    };
    assert_eq!(list(bare).unwrap().models.len(), 1);
}

#[test]
fn the_key_goes_nowhere_else() {
    let (other, asked) = service(None, &[("/v1/models", 200, "", LLAMA)]);
    let to = format!("Location: {other}/v1/models\r\n");
    let to: &'static str = Box::leak(to.into_boxed_str());
    for status in [301, 302, 307, 308] {
        let (url, _) = service(None, Box::leak(Box::new([("/v1/models", status, to, "")])));
        let there = other.strip_prefix("http://").unwrap().to_owned();
        assert_eq!(
            list(at(Like::OpenAi, &url, Some("made-up"))),
            Err(Unlisted::Elsewhere(Some(there)))
        );
    }
    assert!(asked.lock().unwrap().is_empty());
}

#[test]
fn what_is_no_list_is_told_from_what_isnt_there() {
    let of = |answers: Answers| {
        let (url, _) = service(None, answers);
        list(at(Like::OpenAi, &url, None)).unwrap_err()
    };
    assert_eq!(of(&[]), Unlisted::NoList);
    assert_eq!(of(&[("/v1/models", 200, "", "<html>")]), Unlisted::NoList);
    assert_eq!(of(&[("/v1/models", 200, "", "{}")]), Unlisted::NoList);
    assert_eq!(of(&[("/v1/models", 503, "", "")]), Unlisted::Failed(503));
    let nobody = list(at(Like::OpenAi, "http://127.0.0.1:1", None));
    assert_eq!(nobody, Err(Unlisted::NoAnswer));
}
