//! Claude Code, headless: `claude -p` with stream-json input and output. Each request is a
//! `user` message; the turn ends with a `result` message carrying the reply.
//!
//! Of its built-in tools it has only the web search, which runs at Anthropic (`--tools WebSearch`), and
//! beside it skyarch's MCP server (`--strict-mcp-config`); these need no permission prompt of Claude Code's own (the daemon
//! asks); anything else that would prompt is denied. It is Anthropic's unmodified Claude Code, in a
//! copy and folders of skyarch's own (`skyarch_models::claude_code`), signed in by the user: skyarch
//! passes no credentials, and nothing of the user's environment.
//!
//! **Signing in.** Its sign-in is in `~/.local/share/skyarch/claude-code/config/.credentials.json`, or
//! in `anthropic` beside `config` for one to the Console without an API key; a Claude Code that the
//! user installed has its own elsewhere. The file's time is that of its last change, the sign-in's
//! renewal or that of an MCP server's, which it has too: the sign-in may be older. How long it lasts
//! isn't documented, so not known; Claude Code renews it by itself.
//!
//! **Usage limits.** Claude Code reports them itself, so skyarch never needs its token: the
//! `get_usage` control request answers with every limit of the plan, without asking a model
//! ([`read_limits`], and after a turn in the running session), and a `rate_limit_event` message
//! comes with the windows that moved during a turn ([`limits`]). Its answer is marked experimental,
//! so it is read tolerantly.
//!
//! **Spend.** A `result` message has what each model used and what that costs at list prices. On a
//! subscription that is not money spent, so it counts only when Claude Code runs on an API key or
//! a cloud platform. A turn that is stopped before its `result` counts by the tokens in the
//! `assistant` messages until then. Those come while a reply is still being written, so some of
//! it is always left out, and said to be.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::Path;
use std::process::{ChildStdin, Command};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use skyarch_model::{Use, of_message};
use skyarch_models::agents::Agent;
use skyarch_models::claude_code::{ACCOUNT, ID, Places};
use skyarch_models::own::Passing;

use super::probe::{STATUS_LIMIT, Talk, Told, capitalized, finished};
use super::{
    Driver, Event, LIMITS_EVERY, TOOL_TIMEOUT, instructions, mcp_server, not_signed_in, searched,
    send, sign_out_with,
};

use crate::attachments::Given;
use crate::gateway::Way;
use crate::limits::{Billing, Covers, Limit, Reading, State, label_for, window_label, words};
use skyarch_model::PDF;

/// The control request that asks for the usage limits, by its ID.
const USAGE: &str = "skyarch-usage";

/// How its reply begins when nobody is signed in; what follows is about its own terminal interface.
const SIGNED_OUT: &str = "Not logged in";

/// Claude Code's folder in memory for one process, and that process's command, as yet without arguments.
fn own() -> Result<(Passing, Command), String> {
    crate::startup::agent_agreed(ID, "Claude Code")?;
    let passing = Passing::new(ID).map_err(|e| e.to_string())?;
    let command = Places::user().and_then(|places| places.command(&passing));
    Ok((passing, command.map_err(|e| e.to_string())?))
}

/// The command and the driver of a conversation, with `model` and `effort` as Claude Code names them
/// (`opus`, `high`); None: its own default.
pub fn start(
    skyarch: &Path,
    model: Option<&str>,
    effort: Option<&str>,
    way: Option<&Way>,
) -> Result<(Command, Claude), String> {
    let runtime = skyarch_models::own::runtime().map_err(|e| e.to_string())?;
    let (passing, mut command) = own()?;
    let model = way.map(|way| way.model.as_str()).or(model);
    converse(&mut command, &mcp_server(skyarch, &runtime), model, effort);
    if let Some(way) = way {
        through(&mut command, way);
    }
    let driver = Claude {
        by_key: way.is_some(),
        _passing: Some(passing),
        ..Claude::default()
    };
    Ok((command, driver))
}

/// Has `command` hold a conversation with the tools of `server`.
fn converse(command: &mut Command, server: &Value, model: Option<&str>, effort: Option<&str>) {
    let servers = json!({ "mcpServers": { "skyarch": server } });
    headless(command, SEARCH);
    command
        .arg("--mcp-config")
        .arg(servers.to_string())
        .args(["--allowedTools", &format!("mcp__skyarch,{SEARCH}")])
        .args([
            "--permission-mode",
            "dontAsk",
            "--permission-prompts",
            "none",
        ])
        .args(["--system-prompt", &instructions(true)])
        // A tool call may wait for the person's approval: Claude Code must not give up first, nor
        // take a call without news for one that hangs (after 30 minutes by default; 0 is never).
        .env("MCP_TOOL_TIMEOUT", TOOL_TIMEOUT.as_millis().to_string())
        .env("CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT", "0")
        // Nor go on without the outcome: after two minutes it would put the call in the background,
        // and could end its reply while the person still reads the card.
        .env("CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS", "0");
    if let Some(model) = model {
        command.args(["--model", model]);
    }
    if let Some(effort) = effort {
        command.args(["--effort", effort]);
    }
}

/// Has `command` ask the person's own model: Anthropic's documented settings for a gateway
/// (<https://code.claude.com/docs/en/llm-gateway-connect>).
fn through(command: &mut Command, way: &Way) {
    command
        .env("ANTHROPIC_BASE_URL", way.address())
        .env("ANTHROPIC_AUTH_TOKEN", &way.token)
        // What it would ask a smaller model, too: the way leads to one model.
        .env("ANTHROPIC_DEFAULT_HAIKU_MODEL", &way.model)
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
}

/// The one tool of its own that it has in a conversation. The search runs at Anthropic, which gets the
/// words searched for; nothing is fetched from here, and what it finds are titles and links.
const SEARCH: &str = "WebSearch";

/// Has `command` speak stream-json, with `tools` of its own and none of others, and keep no session.
fn headless(command: &mut Command, tools: &str) {
    command
        .args(["-p", "--input-format", "stream-json"])
        .args(["--output-format", "stream-json", "--verbose"])
        .args(["--tools", tools])
        .args(["--strict-mcp-config", "--no-session-persistence"])
        // None of its settings files, which it reads again when they change and which can name another address for
        // all it asks: a conversation under way would go there. An administrator's hold all the same.
        .args(["--setting-sources", ""]);
}

/// One that is asked about itself, not a model. Its folder goes with the first of these, so that is
/// kept until it has ended.
pub(super) fn ask(harness: &'static Agent) -> Result<(Passing, Talk), String> {
    let (passing, mut command) = own()?;
    headless(&mut command, "");
    Ok((passing, Talk::start(harness, command)?))
}

/// Asks for the plan's limits only: no scan of the user's transcripts.
fn usage_request() -> Value {
    json!({
        "type": "control_request",
        "request_id": USAGE,
        "request": { "subtype": "get_usage", "skip_behaviors": true },
    })
}

#[derive(Debug, Default)]
pub struct Claude {
    /// Whether it asks with a key of the person's, through skyarch's gateway.
    by_key: bool,
    /// Whether requests are paid by use, as the session's `init` message says.
    api_key: bool,
    /// What each model had used when the last result came: older versions report only totals.
    totals: HashMap<String, (Use, f64)>,
    /// The model it runs on, as `init` says.
    model: String,
    /// The cloud platform its requests go to, once a result has named one.
    platform: Option<String>,
    /// What each request of the turn under way used, by its message's ID; None between turns.
    turn: Option<BTreeMap<String, Vec<Use>>>,
    /// When the limits were last asked for.
    asked: Option<Instant>,
    /// How many turns were interrupted: each request to the harness has its own ID.
    interrupts: u32,
    /// How many messages it was handed in the middle of a turn, and the last of them, until a result says that
    /// it was read: that result ends the turn.
    steers: u32,
    unread: Option<String>,
    /// Whether it has said that it has it.
    has: bool,
    /// The web searches told, by their calls' IDs: a message comes in parts, and may come again.
    searches: HashSet<String>,
    /// Its folder in memory, deleted with this.
    _passing: Option<Passing>,
}

impl Claude {
    /// Whether a `result` came before it read what it was handed last: it then answers that in a turn of its
    /// own, which follows by itself and ends the request.
    fn goes_on(&self, result: &Value) -> bool {
        // One that doesn't say what it answers has answered all.
        let answered = result["user_message_uuids"].as_array();
        let unread = self.unread.as_deref().zip(answered);
        unread.is_some_and(|(unread, answered)| answered.iter().all(|id| id != unread))
    }
}

impl Driver for Claude {
    fn begin(&mut self, input: &mut ChildStdin, prompt: &Given) -> io::Result<()> {
        // One still open was interrupted and never got its result. The next result tells what was
        // used since the last, so both turns: neither counts by its messages while that may come.
        self.turn.get_or_insert_default();
        send(
            input,
            &json!({
                "type": "user",
                "message": { "role": "user", "content": content(prompt) },
            }),
        )
    }

    fn message(&mut self, input: &mut ChildStdin, message: Value) -> io::Result<Vec<Event>> {
        if message["type"] == "system" && message["subtype"] == "init" {
            self.api_key = self.by_key || pays_by_use(&message);
            self.model = plain(message["model"].as_str().unwrap_or_default());
            // It says so before its first request goes out, so before its model may use any.
            if let Err(why) = check_tools(&message["tools"]) {
                return Ok(vec![Event::Done(Err(why))]);
            }
        }
        if message["type"] == "control_response"
            && message["response"]["request_id"] == after(self.steers)["request_id"]
        {
            self.has = true;
        }
        let mut events = Vec::new();
        if message["type"] == "assistant" {
            self.note(&message["message"]);
            events = self.searches_in(&message["message"]);
        }
        if message["type"] == "result" {
            self.searches.clear();
            events = self.spent(&message);
            // A turn interrupted in its first request may end without its use being told.
            let noted = self.turn.as_ref().is_some_and(|turn| !turn.is_empty());
            if events.is_empty() && noted {
                events = self.stopped();
            }
            self.turn = None;
            if self.goes_on(&message) {
                self.turn = Some(BTreeMap::new());
                let said = message["result"].as_str().filter(|said| !said.is_empty());
                events.extend(said.map(|said| Event::Step(json!({ "answer": said }))));
                return Ok(events);
            }
            self.unread = None;
            if !self.api_key && self.asked.is_none_or(|t| t.elapsed() >= LIMITS_EVERY) {
                self.asked = Some(Instant::now());
                // The answer comes after the turn: the session's reader hands it on ([`limits`]).
                // Not being able to ask doesn't undo the turn, which is done.
                let _ = send(input, &usage_request());
            }
        }
        events.extend(read(&message));
        Ok(events)
    }

    fn steer(&mut self, input: &mut ChildStdin, message: &Given) -> io::Result<bool> {
        self.steers += 1;
        let number = self.steers;
        self.has = false;
        let id = message_id(number);
        send(input, &steering(&id, message))?;
        self.unread = Some(id);
        // It reads its input in order: the answer to this says that it has what came before.
        send(input, &after(number))?;
        Ok(true)
    }

    fn steered(&mut self) -> Option<bool> {
        self.has.then_some(true)
    }

    fn interrupt(&mut self, input: &mut ChildStdin, _process: u32) -> io::Result<bool> {
        self.unread = None;
        self.interrupts += 1;
        send(input, &interrupt(self.interrupts))?;
        Ok(true)
    }

    fn model(&self) -> Option<&str> {
        Some(self.model.as_str()).filter(|m| !m.is_empty())
    }

    fn has_sign_in(&self) -> bool {
        true
    }

    fn stopped(&mut self) -> Vec<Event> {
        let platform = self.platform.clone();
        let provider = platform.or_else(|| self.api_key.then(|| "anthropic".to_owned()));
        let (Some(turn), Some(provider)) = (self.turn.take(), provider) else {
            return Vec::new();
        };
        let unknown = Use {
            model: self.model.clone(),
            ..Use::default()
        };
        turn.into_values()
            .flatten()
            .chain([unknown])
            .map(|used| Event::Spent {
                provider: provider.clone(),
                used,
                estimated: true,
            })
            .collect()
    }
}

/// What Claude Code's own SDK sends to interrupt a turn, which then ends with its `result`.
/// With what waits to be read, which would start a turn of its own.
fn interrupt(number: u32) -> Value {
    json!({
        "type": "control_request",
        "request_id": format!("skyarch-interrupt-{number}"),
        "request": { "subtype": "interrupt", "cancel_queued": true },
    })
}

/// The ID of the message handed over as the `number`th, which it wants to be a UUID.
fn message_id(number: u32) -> String {
    format!("{number:08x}-0000-4000-8000-000000000000")
}

/// A message's content: what is attached, as the Messages API has it, and the text.
fn content(message: &Given) -> Vec<Value> {
    let text = json!({ "type": "text", "text": message.text });
    super::blocks(message, text, |file| {
        let kind = if file.mime == PDF {
            "document"
        } else {
            "image"
        };
        json!({
            "type": kind,
            "source": { "type": "base64", "media_type": file.mime, "data": file.data() },
        })
    })
}

/// A message for the middle of a turn: read once the tools that run are done, or as the next turn.
fn steering(id: &str, message: &Given) -> Value {
    json!({
        "type": "user",
        "uuid": id,
        "message": { "role": "user", "content": content(message) },
        "parent_tool_use_id": null,
        "priority": "next",
    })
}

/// Something harmless to ask right after the `number`th message, for its answer: to take back a message that
/// there is none of.
fn after(number: u32) -> Value {
    json!({
        "type": "control_request",
        "request_id": format!("skyarch-steer-{number}"),
        "request": { "subtype": "cancel_async_message", "message_uuid": message_id(0) },
    })
}

/// A model's name without what Claude Code adds to it: `claude-opus-5-5[1m]`.
fn plain(model: &str) -> String {
    model.split('[').next().unwrap_or(model).to_owned()
}

/// Whether a session's `init` message says it runs on an API key.
fn pays_by_use(init: &Value) -> bool {
    init["apiKeySource"].as_str().is_some_and(|s| s != "none")
}

impl Claude {
    /// The web searches that `message` begins, each told once.
    fn searches_in(&mut self, message: &Value) -> Vec<Event> {
        let parts = message["content"].as_array().into_iter().flatten();
        parts
            .filter(|part| part["type"] == "tool_use" && part["name"] == SEARCH)
            .filter(|part| {
                let id = part["id"].as_str().unwrap_or_default();
                self.searches.insert(id.to_owned())
            })
            .map(|part| searched(part["input"]["query"].as_str()))
            .collect()
    }

    /// Keeps what a request of the turn has used so far. Its message comes in parts, each with the
    /// same ID and the counts until then.
    fn note(&mut self, message: &Value) {
        let (Some(turn), Some(id)) = (&mut self.turn, message["id"].as_str()) else {
            return;
        };
        let mut uses = of_message(message);
        uses.iter_mut()
            .for_each(|used| used.model = plain(&used.model));
        // What Claude Code writes itself (an error, in the model's place) was no request.
        uses.retain(|used| !used.is_empty() && !used.model.starts_with('<'));
        let output = |uses: &[Use]| uses.iter().map(|used| used.output).sum::<u64>();
        let known = turn.get(id).map_or(0, |known| output(known));
        if output(&uses) >= known && !uses.is_empty() {
            turn.insert(id.to_owned(), uses);
        }
    }

    /// What the requests since the last result cost, if they were paid by use.
    fn spent(&mut self, result: &Value) -> Vec<Event> {
        let since = result["model_usage_since_last_result"].as_object();
        let Some(models) = since.or(result["modelUsage"].as_object()) else {
            return Vec::new();
        };
        let mut events = Vec::new();
        for (model, counts) in models {
            let count = |field: &str| counts[field].as_u64().unwrap_or(0);
            let long = count("cacheCreationEphemeral1hInputTokens");
            let now = Use {
                model: plain(model),
                input: count("inputTokens"),
                cache_read: count("cacheReadInputTokens"),
                cache_write: count("cacheCreationInputTokens").saturating_sub(long),
                cache_write_long: long,
                output: count("outputTokens"),
                reasoning: count("thinkingTokens"),
                ..Use::default()
            };
            let cost = counts["costUSD"].as_f64().unwrap_or(0.0);
            let (mut used, mut used_cost) = (now.clone(), cost);
            if since.is_none() {
                let before = self.totals.insert(model.clone(), (now.clone(), cost));
                // Totals that fell have started over.
                if let Some((before, before_cost)) =
                    before.filter(|(b, _)| b.prompt() <= now.prompt() && b.output <= now.output)
                {
                    used.input = now.input.saturating_sub(before.input);
                    used.cache_read = now.cache_read.saturating_sub(before.cache_read);
                    used.cache_write = now.cache_write.saturating_sub(before.cache_write);
                    used.cache_write_long =
                        now.cache_write_long.saturating_sub(before.cache_write_long);
                    used.output = now.output.saturating_sub(before.output);
                    used.reasoning = now.reasoning.saturating_sub(before.reasoning);
                    used_cost = (cost - before_cost).max(0.0);
                }
            }
            let provider = match counts["provider"].as_str() {
                None | Some("firstParty") => "anthropic",
                Some(other) => other,
            };
            if provider != "anthropic" {
                self.platform = Some(provider.to_owned());
            }
            let paid = self.api_key || provider != "anthropic";
            if !paid || used.prompt() + used.output == 0 {
                continue;
            }
            // A model it has no price for is costed at another model's: a guess, not a price.
            let priced = counts["costUSD"].is_number() && counts["costBasis"] != "unknown";
            used.cost = priced.then_some(used_cost);
            events.push(Event::Spent {
                provider: provider.to_owned(),
                used,
                // Claude Code's own estimate, by list prices.
                estimated: true,
            });
        }
        events
    }
}

/// Whether nobody is signed in to it, as it says itself; None when it doesn't say, or is no longer
/// waited for (`stopping`).
pub fn signed_out(harness: &'static Agent, stopping: &dyn Fn() -> bool) -> Option<bool> {
    says_signed_out(&auth_status(harness, STATUS_LIMIT, stopping)?)
}

/// What `claude auth status --json` told within `limit`; None as in [`finished`].
pub(super) fn auth_status(
    harness: &'static Agent,
    limit: Duration,
    stopping: &dyn Fn() -> bool,
) -> Option<Told> {
    let (_passing, mut command) = own().ok()?;
    command.args(["auth", "status", "--json"]);
    finished(harness, command, limit, stopping)
}

/// [`signed_out`], of what `claude auth status --json` told.
fn says_signed_out(told: &Told) -> Option<bool> {
    let status: Value = serde_json::from_slice(&told.stdout).ok()?;
    status["loggedIn"].as_bool().map(|signed_in| !signed_in)
}

/// Signs it out of its one account, by its own command. Its processes end first, a request that runs
/// included.
pub fn sign_out(harness: &'static Agent, account: &str) -> Result<(), String> {
    if account != ACCOUNT {
        return Err(format!(
            "Claude Code is only signed in to an Anthropic account: sign out of `{ACCOUNT}`"
        ));
    }
    let passing = Passing::new(ID).map_err(|e| e.to_string())?;
    let command = Places::user().and_then(|places| places.sign_out(&passing));
    sign_out_with(command.map_err(|e| e.to_string())?, harness)
}

/// Reads the usage limits, without a model turn.
pub fn read_limits(harness: &'static Agent) -> Result<Reading, String> {
    if signed_out(harness, &|| false) == Some(true) {
        return Ok(Reading {
            billing: Billing::SignedOut,
            full: true,
            ..Reading::default()
        });
    }
    let (_passing, mut talk) = ask(harness)?;
    talk.send(&usage_request())?;
    let answer = talk.wait(is_usage)?;
    usage(&answer["response"]["response"])
        .ok_or_else(|| "Claude Code couldn't read its usage limits".into())
}

fn is_usage(message: &Value) -> bool {
    message["type"] == "control_response" && message["response"]["request_id"] == USAGE
}

/// What a message of a running session says about the usage limits, if anything.
pub fn limits(message: &Value) -> Option<Reading> {
    match message["type"].as_str()? {
        "rate_limit_event" => event(&message["rate_limit_info"]),
        "control_response" if is_usage(message) => usage(&message["response"]["response"]),
        "system" if message["subtype"] == "init" && pays_by_use(message) => Some(Reading {
            billing: Billing::PayPerUse,
            full: true,
            ..Reading::default()
        }),
        _ => None,
    }
}

/// Seconds since 1970 of a time as Claude writes it: `2026-12-21T21:10:00+00:00`.
fn seconds(time: &Value) -> Option<i64> {
    let time: jiff::Timestamp = time.as_str()?.parse().ok()?;
    Some(time.as_second())
}

/// What a window's name says: its length, and what it covers. `five_hour` is 5 hours of
/// everything, `seven_day_opus` a week of Opus. None for a name of another kind.
fn window(name: &str) -> Option<(u64, Option<Covers>)> {
    let mut parts = name.splitn(3, '_');
    let number = match parts.next()? {
        "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "twelve" => 12,
        "fourteen" => 14,
        "thirty" => 30,
        digits => digits.parse().ok()?,
    };
    let unit = match parts.next()?.trim_end_matches('s') {
        "minute" => 1,
        "hour" => 60,
        "day" => 24 * 60,
        "week" => 7 * 24 * 60,
        _ => return None,
    };
    let covers = parts.next().map(|scope| Covers {
        kind: match scope {
            "opus" | "sonnet" | "haiku" | "fable" | "mythos" => "model",
            _ => "other",
        }
        .into(),
        name: words(scope),
    });
    Some((number * unit, covers))
}

/// A limit named `id`, labelled by what its name says, else by the name itself.
fn named(id: &str) -> Limit {
    let (window_minutes, covers) = window(id).unzip();
    let covers = covers.flatten();
    let label = match window_minutes {
        Some(minutes) => label_for(window_label(minutes), covers.as_ref()),
        None => words(id),
    };
    Limit {
        id: id.to_owned(),
        label,
        window_minutes,
        covers,
        ..Limit::default()
    }
}

/// The paid usage beyond the plan.
fn extra_usage() -> Limit {
    Limit {
        beyond_plan: true,
        ..named("extra_usage")
    }
}

/// A model's or feature's name as part of a limit's ID: `Opus 5` is `opus_5`.
fn key(name: &str) -> String {
    name.to_lowercase().replace([' ', '-', '.'], "_")
}

/// The limits in a `rate_limit_event`: the windows that moved. `utilization` is a fraction.
fn event(info: &Value) -> Option<Reading> {
    let limit = |id: &str, window: &Value| {
        let limit = match id {
            // Some models' own weekly window, without saying whose: `get_usage`, asked after the
            // turn, has the same one by the model's name.
            "seven_day_overage_included" => return None,
            "overage" => extra_usage(),
            _ => named(id),
        };
        // Rounded: a fraction such as 0.28 isn't exactly 28 percent.
        let used_percent = window["utilization"]
            .as_f64()
            .map(|u| (u * 1000.0).round() / 10.0);
        Some(Limit {
            used_percent,
            resets_at: window["resetsAt"].as_i64(),
            state: match window["status"].as_str() {
                Some("rejected") => State::Reached,
                Some("allowed_warning") => State::Near,
                _ => State::of(used_percent),
            },
            ..limit
        })
    };
    let limits: Vec<Limit> = match info["unifiedWindows"].as_object() {
        Some(windows) if !windows.is_empty() => windows
            .iter()
            .filter(|(_, window)| window.is_object())
            .filter_map(|(id, window)| limit(id, window))
            .collect(),
        _ => info["rateLimitType"]
            .as_str()
            .and_then(|id| limit(id, info))
            .into_iter()
            .collect(),
    };
    (!limits.is_empty()).then_some(Reading {
        billing: Billing::Subscription,
        plan: None,
        limits,
        full: false,
    })
}

/// The windows `get_usage` documents by name; it has them beside `limits`, a list that also says
/// how each stands.
const DOCUMENTED: [&str; 5] = [
    "five_hour",
    "seven_day",
    "seven_day_opus",
    "seven_day_sonnet",
    "seven_day_oauth_apps",
];

/// Every limit in the answer to `get_usage`. None: it couldn't read them.
fn usage(answer: &Value) -> Option<Reading> {
    let plan = answer["subscription_type"].as_str();
    let rates = &answer["rate_limits"];
    if !rates.is_object() {
        let by_use = plan.is_none() && answer["rate_limits_available"] == false;
        return by_use.then(|| Reading {
            billing: Billing::PayPerUse,
            full: true,
            ..Reading::default()
        });
    }
    // From where on the provider's own meters warn.
    let warning = rates["meter"]["warning"].as_f64();
    let state = |percent: Option<f64>, severity: Option<&str>| match (percent, severity) {
        (Some(p), _) if p >= 100.0 => State::Reached,
        (Some(_), Some("normal")) => State::Ok,
        (_, Some(severity)) if severity != "normal" => State::Near,
        (Some(p), None) if warning.is_some_and(|w| p >= w) => State::Near,
        _ => State::of(percent),
    };
    let mut limits: Vec<Limit> = Vec::new();
    let mut add = |limit: Limit| {
        if !limits.iter().any(|l| l.id == limit.id) {
            limits.push(limit);
        }
    };
    let listed = rates["limits"].as_array().filter(|l| !l.is_empty());
    for entry in listed.into_iter().flatten() {
        let Some(kind) = entry["kind"].as_str() else {
            continue;
        };
        let scope = |of: &str| entry["scope"][of]["display_name"].as_str();
        let covers = scope("model")
            .map(|name| ("model", name))
            .or(scope("surface").map(|name| ("feature", name)))
            .map(|(kind, name)| Covers {
                kind: kind.into(),
                name: name.to_owned(),
            });
        let scope_key = entry["scope_key"]
            .as_str()
            .map(str::to_owned)
            .or(covers.as_ref().map(|c| key(&c.name)));
        // The names the events use, for the kinds that are the same.
        let base = named(match kind {
            "session" if rates["five_hour"].is_object() => "five_hour",
            "weekly_all" | "weekly_scoped" => "seven_day",
            other => other,
        });
        let used_percent = entry["percent"].as_f64();
        add(Limit {
            id: match scope_key {
                Some(scope) => format!("{}_{scope}", base.id),
                None => base.id,
            },
            label: label_for(base.label, covers.as_ref()),
            window_minutes: base.window_minutes,
            covers,
            used_percent,
            resets_at: seconds(&entry["resets_at"]),
            state: state(used_percent, entry["severity"].as_str()),
            ..Limit::default()
        });
    }
    // The named windows the list doesn't have. Without a list, any name with a share used is a
    // limit, also one not known here.
    let others = rates.as_object().into_iter().flatten().map(|(id, _)| id);
    for id in DOCUMENTED
        .into_iter()
        .chain(others.map(String::as_str).filter(|_| listed.is_none()))
        .filter(|id| *id != "extra_usage")
    {
        let window = &rates[id];
        let Some(percent) = window["utilization"].as_f64() else {
            continue;
        };
        let dollars = |field: &str| window[field].as_f64();
        let (used, max) = (dollars("used_dollars"), dollars("limit_dollars"));
        let left = dollars("remaining_dollars");
        add(Limit {
            used_percent: Some(percent),
            unit: used.or(max).or(left).map(|_| "USD".into()),
            used,
            max,
            left,
            resets_at: seconds(&window["resets_at"]),
            state: state(Some(percent), None),
            ..named(id)
        });
    }
    let by_model = rates["model_scoped"]
        .as_array()
        .filter(|_| listed.is_none());
    for model in by_model.into_iter().flatten() {
        let Some(name) = model["display_name"].as_str() else {
            continue;
        };
        let covers = Some(Covers {
            kind: "model".into(),
            name: name.to_owned(),
        });
        let weekly = named("seven_day");
        let used_percent = model["utilization"].as_f64();
        add(Limit {
            id: format!("{}_{}", weekly.id, key(name)),
            label: label_for(weekly.label, covers.as_ref()),
            window_minutes: weekly.window_minutes,
            covers,
            used_percent,
            resets_at: seconds(&model["resets_at"]),
            state: state(used_percent, None),
            ..Limit::default()
        });
    }
    let extra = &rates["extra_usage"];
    if extra["is_enabled"] == true {
        // Amounts are in the currency's minor units: cents.
        let places = extra["decimal_places"].as_i64().unwrap_or(2);
        let amount = |v: &Value| v.as_f64().map(|v| v / 10f64.powi(places as i32));
        let used_percent = extra["utilization"].as_f64();
        let max = amount(&extra["monthly_limit"]);
        add(Limit {
            used_percent: used_percent.filter(|_| max.is_some()),
            used: amount(&extra["used_credits"]),
            max,
            unit: Some(extra["currency"].as_str().unwrap_or("USD").to_uppercase()),
            unlimited: max.is_none(),
            state: match max {
                Some(_) => state(used_percent, None),
                None => State::Ok,
            },
            ..extra_usage()
        });
    }
    Some(Reading {
        billing: Billing::Subscription,
        plan: plan.map(|plan| format!("Claude {}", capitalized(plan))),
        limits,
        full: true,
    })
}

/// Whether the model of a session has skyarch's tools and its own search alone, by what `init` lists.
/// One that lists none, or not in this way, isn't trusted to have no others.
fn check_tools(tools: &Value) -> Result<(), String> {
    let Some(tools) = tools.as_array() else {
        return Err("Claude Code didn't say which tools its model has, so it was stopped".into());
    };
    let own = crate::mcp::names();
    let known = |name: &str| {
        // By their whole names: another server's could begin like them.
        let name_there = name.strip_prefix("mcp__skyarch__");
        name == SEARCH || name_there.is_some_and(|name| own.iter().any(|own| own == name))
    };
    let others: Vec<&str> = tools
        .iter()
        .map(|tool| tool.as_str().unwrap_or("one without a name"))
        .filter(|name| !known(name))
        .collect();
    if others.is_empty() {
        return Ok(());
    }
    Err(format!(
        "Claude Code gave its model other tools than skyarch's and its web search ({}), so it was \
         stopped",
        others.join(", ")
    ))
}

/// What a message of Claude Code's means for the request.
fn read(message: &Value) -> Option<Event> {
    match message["type"].as_str()? {
        "system" if message["subtype"] == "init" => {
            let skyarch = message["mcp_servers"]
                .as_array()?
                .iter()
                .find(|s| s["name"] == "skyarch")?;
            (skyarch["status"] == "failed").then(|| {
                Event::Done(Err(
                    "Claude Code couldn't start skyarch's tools (skyarch mcp)".into(),
                ))
            })
        }
        "result" => {
            let text = message["result"].as_str().unwrap_or_default().to_owned();
            let ok = message["subtype"] == "success" && message["is_error"] != true;
            Some(Event::Done(if ok {
                Ok(text)
            } else if text.is_empty() {
                Err(format!(
                    "Claude Code failed ({})",
                    message["subtype"].as_str().unwrap_or("no reason given")
                ))
            } else if text.starts_with(SIGNED_OUT) {
                Err(not_signed_in(ID))
            } else {
                Err(format!("Claude Code: {text}"))
            }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::process::Stdio;

    use skyarch_models::shared::Speaks;

    use super::*;

    #[test]
    fn with_a_key_of_the_persons_it_asks_the_gateway() {
        let way = Way::for_test("anthropic", "claude-sonnet-5-5", Speaks::Messages);
        let mut command = Command::new("claude");
        through(&mut command, &way);
        let set = |name: &str| {
            let mut all = command.get_envs();
            let (_, value) = all.find(|(is, _)| *is == name)?;
            value?.to_str()
        };
        assert_eq!(set("ANTHROPIC_BASE_URL"), Some("http://127.0.0.1:7"));
        assert_eq!(set("ANTHROPIC_AUTH_TOKEN"), Some("a-token"));
        assert_eq!(
            set("ANTHROPIC_DEFAULT_HAIKU_MODEL"),
            Some("claude-sonnet-5-5")
        );
        assert_eq!(set("ANTHROPIC_API_KEY"), None);
    }

    #[test]
    fn claude_code_is_signed_out_only_when_it_says_so() {
        for (stdout, out) in [
            (r#"{"loggedIn": true}"#, Some(false)),
            (r#"{"loggedIn": false}"#, Some(true)),
            ("unknown command", None),
            ("{}", None),
            ("", None),
        ] {
            let told = Told {
                code: Some(1),
                stdout: stdout.into(),
                ..Told::default()
            };
            assert_eq!(says_signed_out(&told), out, "{stdout}");
        }
    }

    #[test]
    fn a_result_ends_the_request() {
        let ok = json!({"type":"result","subtype":"success","is_error":false,"result":"Done."});
        assert!(matches!(read(&ok), Some(Event::Done(Ok(text))) if text == "Done."));
        let login = json!({"type":"result","subtype":"success","is_error":true,
            "result":"Not logged in · Please run /login"});
        assert!(
            matches!(read(&login), Some(Event::Done(Err(why))) if why.contains("sign-in claude-code"))
        );
        let limit = json!({"type":"result","subtype":"error_max_turns","is_error":true});
        assert!(matches!(read(&limit), Some(Event::Done(Err(why))) if why.contains("max_turns")));
    }

    #[test]
    fn an_interrupted_turn_ends_with_its_result() {
        let asked = interrupt(1);
        assert_eq!(asked["type"], "control_request");
        assert_eq!(asked["request"]["subtype"], "interrupt");
        // The answer to the interrupt itself is not the turn's end.
        let answered = json!({"type":"control_response","response":{"subtype":"success",
            "request_id":"skyarch-interrupt-1"}});
        assert!(read(&answered).is_none());
        let ended = json!({"type":"result","subtype":"error_during_execution","is_error":true});
        assert!(matches!(read(&ended), Some(Event::Done(Err(_)))));
    }

    /// As Claude Code 2.1.352 answers, seen with a stand-in for the model.
    #[test]
    fn what_is_handed_over_ends_with_the_result_that_answers_it() {
        let mut cat = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut input = cat.stdin.take().unwrap();
        let mut claude = Claude::default();
        let has = json!({"type":"control_response","response":{"subtype":"success",
            "request_id":"skyarch-steer-1","response":{"cancelled":false}}});
        let result = |answered: Value| {
            json!({"type":"result","subtype":"success","result":"Done.",
            "user_message_uuids": answered})
        };
        let ends = |events: &[Event]| events.iter().any(|e| matches!(e, Event::Done(Ok(_))));
        claude.begin(&mut input, &"open it".into()).unwrap();
        assert!(claude.steer(&mut input, &"in dark".into()).unwrap());
        assert_eq!(claude.steered(), None);
        claude.message(&mut input, has.clone()).unwrap();
        assert_eq!(claude.steered(), Some(true));
        // The turn ended before it read that: another follows by itself, and is the request's too.
        let events = claude
            .message(&mut input, result(json!(["first"])))
            .unwrap();
        assert!(
            !ends(&events)
                && matches!(&events[..], [Event::Step(step)] if step["answer"] == "Done.")
        );
        assert!(claude.turn.is_some());
        let events = claude
            .message(&mut input, result(json!([message_id(1)])))
            .unwrap();
        assert!(ends(&events) && claude.turn.is_none());
        // An answer to the first says nothing of the second.
        claude.begin(&mut input, &"close it".into()).unwrap();
        claude.steer(&mut input, &"not that".into()).unwrap();
        claude.message(&mut input, has).unwrap();
        assert_eq!(claude.steered(), None);
        // A stop takes back what wasn't read.
        claude.interrupt(&mut input, 0).unwrap();
        let events = claude
            .message(&mut input, result(json!(["third"])))
            .unwrap();
        assert!(ends(&events));
        assert_eq!(interrupt(1)["request"]["cancel_queued"], true);
        // One that doesn't say what it answers ends the turn.
        claude.steer(&mut input, &"more".into()).unwrap();
        assert!(ends(
            &claude.message(&mut input, result(Value::Null)).unwrap()
        ));
        drop(input);
        let _ = cat.wait();
    }

    #[test]
    fn a_failed_skyarch_server_ends_it_too() {
        let failed = json!({"type":"system","subtype":"init",
            "mcp_servers":[{"name":"skyarch","status":"failed"}]});
        assert!(matches!(read(&failed), Some(Event::Done(Err(_)))));
        let connected = json!({"type":"system","subtype":"init",
            "mcp_servers":[{"name":"skyarch","status":"connected"}]});
        assert!(read(&connected).is_none());
        assert!(read(&json!({"type":"assistant","message":{}})).is_none());
    }

    #[test]
    fn it_runs_with_no_tools_of_its_own() {
        let mut command = Command::new("/usr/bin/claude");
        let ours = mcp_server(Path::new("/usr/bin/skyarch"), Path::new("/run/user/7"));
        converse(&mut command, &ours, Some("opus"), Some("high"));
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let after = |flag: &str| {
            let i = args.iter().position(|a| a == flag).unwrap();
            args[i + 1].clone()
        };
        assert_eq!(after("--tools"), "WebSearch");
        assert!(args.contains(&"--strict-mcp-config".to_owned()));
        let sources = args.iter().position(|arg| arg == "--setting-sources");
        assert_eq!(args[sources.unwrap() + 1], "");
        assert_eq!(after("--allowedTools"), "mcp__skyarch,WebSearch");
        assert!(after("--system-prompt").contains("your own web search"));
        // Asked about itself it has none.
        let mut asked = Command::new("/usr/bin/claude");
        headless(&mut asked, "");
        let asked: Vec<&std::ffi::OsStr> = asked.get_args().collect();
        let tools = asked.iter().position(|a| *a == "--tools").unwrap();
        assert_eq!(asked[tools + 1], "");
        assert!(!args.iter().any(|a| a == "--bare"));
        let servers: Value = serde_json::from_str(&after("--mcp-config")).unwrap();
        assert_eq!(servers["mcpServers"]["skyarch"]["args"], json!(["mcp"]));
        // Its own environment has another, or none.
        assert_eq!(
            servers["mcpServers"]["skyarch"]["env"],
            json!({ "XDG_RUNTIME_DIR": "/run/user/7" })
        );
        assert_eq!(
            (after("--model"), after("--effort")),
            ("opus".into(), "high".into())
        );
    }

    #[test]
    fn it_is_stopped_with_any_other_tool() {
        let ours: Vec<String> = crate::mcp::names()
            .iter()
            .map(|name| format!("mcp__skyarch__{name}"))
            .collect();
        let with = |more: &[&str]| {
            let mut tools: Vec<&str> = ours.iter().map(String::as_str).collect();
            tools.extend(more);
            json!(tools)
        };
        // Its server's may come later.
        for tools in [
            with(&[]),
            with(&["WebSearch"]),
            json!(["WebSearch"]),
            json!([]),
        ] {
            assert_eq!(check_tools(&tools), Ok(()), "{tools}");
        }
        for other in [
            "WebFetch",
            "Bash",
            "Agent",
            "Task",
            "Read",
            "websearch",
            "mcp__other__observe",
            "mcp__skyarch__other",
            "mcp__skyarch__",
            "",
        ] {
            let why = check_tools(&with(&["WebSearch", other])).unwrap_err();
            assert!(why.contains(other) && why.contains("stopped"), "{why}");
        }
        for unsaid in [Value::Null, json!({}), json!([{ "name": "Bash" }])] {
            assert!(check_tools(&unsaid).is_err(), "{unsaid}");
        }
    }

    #[test]
    fn a_search_is_told_once() {
        let mut cat = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut input = cat.stdin.take().unwrap();
        let mut claude = Claude::default();
        let call = |id: &str, name: &str| {
            json!({ "type": "assistant", "message": { "id": "m", "content": [
                { "type": "text", "text": "Let me look." },
                { "type": "tool_use", "id": id, "name": name, "input": { "query": "salt" } },
            ] } })
        };
        let mut told = |message| claude.message(&mut input, message).unwrap();
        let events = told(call("1", "WebSearch"));
        assert!(matches!(&events[..], [Event::Step(step)]
            if step["said"] == "Searched the web for “salt”"));
        assert!(told(call("1", "WebSearch")).is_empty());
        assert!(told(call("2", "mcp__skyarch__lookup")).is_empty());
        assert_eq!(told(call("3", "WebSearch")).len(), 1);
        drop(input);
        let _ = cat.wait();
    }

    /// What `get_usage` answered on 2026-12-21 (Claude Code 2.1.312, a Team plan), shortened.
    fn answer() -> Value {
        json!({
            "session": { "total_cost_usd": 0, "model_usage": {} },
            "subscription_type": "team",
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": { "utilization": 26, "resets_at": "2026-12-21T21:10:00+00:00",
                    "limit_dollars": null, "used_dollars": null, "remaining_dollars": null },
                "seven_day": { "utilization": 33, "resets_at": "2026-12-24T12:00:00+00:00" },
                "seven_day_opus": null, "cinder_cove": null,
                "extra_usage": { "is_enabled": false, "monthly_limit": null, "used_credits": null,
                    "utilization": null, "currency": null },
                "limits": [
                    { "kind": "session", "group": "session", "percent": 26, "severity": "normal",
                      "resets_at": "2026-12-21T21:10:00+00:00", "scope": null },
                    { "kind": "weekly_all", "group": "weekly", "percent": 33, "severity": "normal",
                      "resets_at": "2026-12-24T12:00:00+00:00", "scope": null },
                    { "kind": "weekly_scoped", "group": "weekly", "percent": 1, "severity": "normal",
                      "resets_at": "2026-12-24T12:00:00+00:00", "scope_key": "fable",
                      "scope": { "model": { "display_name": "Fable", "id": null }, "surface": null } },
                ],
                "meter": { "show_from": 70, "warning": 75, "critical": 90 },
                "model_scoped": [{ "display_name": "Fable", "utilization": 1,
                    "resets_at": "2026-12-24T12:00:00+00:00" }],
            },
            "behaviors": null,
        })
    }

    fn shown(reading: &Reading) -> Vec<(&str, &str, Option<f64>)> {
        let limits = reading.limits.iter();
        limits
            .map(|l| (l.id.as_str(), l.label.as_str(), l.used_percent))
            .collect()
    }

    #[test]
    fn every_limit_of_the_plan_is_read() {
        let reading = usage(&answer()).unwrap();
        assert_eq!(reading.plan.as_deref(), Some("Claude Team"));
        assert!(reading.full && reading.billing == Billing::Subscription);
        let all = [
            ("five_hour", "5 hours", Some(26.0)),
            ("seven_day", "Weekly", Some(33.0)),
            ("seven_day_fable", "Weekly (Fable)", Some(1.0)),
        ];
        assert_eq!(shown(&reading), all);
        assert_eq!(reading.limits[0].window_minutes, Some(300));
        assert_eq!(reading.limits[0].resets_at, Some(1_797_887_400));
        assert_eq!(reading.limits[2].covers.as_ref().unwrap().kind, "model");
        // The same from the documented fields alone.
        let mut older = answer();
        let rates = older["rate_limits"].as_object_mut().unwrap();
        rates.remove("limits");
        assert_eq!(shown(&usage(&older).unwrap()), all);
    }

    #[test]
    fn a_plan_may_have_one_window_or_none() {
        let with = |rates: Value| {
            usage(
                &json!({ "subscription_type": "pro", "rate_limits_available": true,
                "rate_limits": rates }),
            )
            .unwrap()
        };
        let five = with(json!({ "five_hour": { "utilization": 80, "resets_at": null } }));
        assert_eq!(shown(&five), [("five_hour", "5 hours", Some(80.0))]);
        assert_eq!(five.limits[0].state, State::Near);
        assert_eq!(five.limits[0].resets_at, None);
        let weekly = with(json!({ "five_hour": null, "limits": [
            { "kind": "weekly_all", "group": "weekly", "percent": 100, "severity": "critical" }] }));
        assert_eq!(shown(&weekly), [("seven_day", "Weekly", Some(100.0))]);
        assert_eq!(weekly.limits[0].state, State::Reached);
        assert!(with(json!({})).limits.is_empty());
    }

    #[test]
    fn a_kind_of_limit_not_known_here_keeps_its_name() {
        let mut new = answer();
        let list = new["rate_limits"]["limits"].as_array_mut().unwrap();
        list.extend([
            json!({ "kind": "monthly_video", "group": "monthly", "percent": 91, "severity": "warning" }),
            json!({ "percent": 3 }),
            json!("odd"),
        ]);
        let reading = usage(&new).unwrap();
        assert_eq!(reading.limits.len(), 4);
        let video = &reading.limits[3];
        assert_eq!(video.id, "monthly_video");
        assert_eq!(video.label, "Monthly video");
        assert_eq!((video.state, video.window_minutes), (State::Near, None));
        // Also by name, without the list.
        let named = usage(&json!({ "subscription_type": "nova", "rate_limits": {
            "cinder_cove": { "utilization": 7, "resets_at": "not a time" },
            "twelve_hour_cowork": { "utilization": 8 },
            "meter": { "warning": 75 },
        } }))
        .unwrap();
        assert_eq!(named.plan.as_deref(), Some("Claude Nova"));
        let limits = [
            ("cinder_cove", "Cinder cove", Some(7.0)),
            ("twelve_hour_cowork", "12 hours (Cowork)", Some(8.0)),
        ];
        assert_eq!(shown(&named), limits);
    }

    #[test]
    fn extra_usage_is_a_limit_beyond_the_plan() {
        let mut paid = answer();
        paid["rate_limits"]["extra_usage"] = json!({ "is_enabled": true, "monthly_limit": 5000,
            "used_credits": 1250, "utilization": 25, "currency": "usd" });
        let extra = usage(&paid).unwrap().limits.pop().unwrap();
        assert_eq!((extra.used, extra.max), (Some(12.5), Some(50.0)));
        assert_eq!(extra.unit.as_deref(), Some("USD"));
        assert!(extra.beyond_plan && !extra.unlimited);
        paid["rate_limits"]["extra_usage"]["monthly_limit"] = Value::Null;
        assert!(usage(&paid).unwrap().limits.pop().unwrap().unlimited);
    }

    #[test]
    fn an_api_key_has_no_limits_and_a_failed_read_is_none() {
        let key = json!({ "subscription_type": null, "rate_limits_available": false,
            "rate_limits": null });
        assert_eq!(usage(&key).unwrap().billing, Billing::PayPerUse);
        let failed = json!({ "subscription_type": "max", "rate_limits_available": true,
            "rate_limits": null });
        assert_eq!(usage(&failed), None);
        let init =
            |source: &str| json!({ "type": "system", "subtype": "init", "apiKeySource": source });
        let keyed = limits(&init("ANTHROPIC_API_KEY")).unwrap();
        assert_eq!(keyed.billing, Billing::PayPerUse);
        assert_eq!(limits(&init("none")), None);
    }

    #[test]
    fn an_event_changes_the_windows_it_carries() {
        let mut quota = crate::limits::Quota::default();
        quota.take(usage(&answer()).unwrap(), 1_797_880_000);
        let event = json!({ "type": "rate_limit_event", "rate_limit_info": {
            "status": "allowed_warning", "rateLimitType": "five_hour", "utilization": 0.28,
            "resetsAt": 1_797_887_400 } });
        quota.take(limits(&event).unwrap(), 1_797_880_100);
        assert_eq!(quota.limits.len(), 3);
        assert_eq!(quota.limits[0].used_percent, Some(28.0));
        assert_eq!(quota.limits[0].state, State::Near);
        assert_eq!(quota.limits[1].used_percent, Some(33.0));
        assert_eq!(quota.plan.as_deref(), Some("Claude Team"));
        // With every window in one event.
        let windows = json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "allowed",
            "unifiedWindows": {
                "five_hour": { "utilization": 0.3, "resetsAt": 1, "status": "allowed" },
                "seven_day": { "utilization": 1.02, "resetsAt": 2, "status": "rejected" },
                "seven_day_overage_included": { "utilization": 0.1, "resetsAt": 2 } } } });
        let moved = limits(&windows).unwrap();
        assert_eq!(moved.limits.len(), 2);
        assert_eq!(moved.limits[1].state, State::Reached);
        assert_eq!(limits(&json!({ "type": "rate_limit_event" })), None);
    }

    #[test]
    fn spend_counts_only_when_paid_by_use() {
        let result =
            |usage: Value| json!({ "type": "result", "total_cost_usd": 9, "modelUsage": usage });
        let opus = |input: u64, cost: f64| {
            json!({ "claude-opus-5-5[1m]": { "inputTokens": input, "outputTokens": 10 + input,
                "cacheReadInputTokens": 5, "cacheCreationInputTokens": 7,
                "cacheCreationEphemeral1hInputTokens": 3, "costUSD": cost } })
        };
        let spent = |events: Vec<Event>| -> Vec<(String, Use)> {
            let events = events.into_iter();
            events
                .filter_map(|e| match e {
                    Event::Spent { provider, used, .. } => Some((provider, used)),
                    Event::Done(_) | Event::Text(_) | Event::Step(_) => None,
                })
                .collect()
        };
        let mut subscribed = Claude::default();
        assert!(spent(subscribed.spent(&result(opus(100, 0.5)))).is_empty());

        // Totals of the session: each result counts what was added.
        let mut keyed = Claude {
            api_key: true,
            ..Claude::default()
        };
        let first = spent(keyed.spent(&result(opus(100, 0.5))));
        assert_eq!(first[0].0, "anthropic");
        assert_eq!(first[0].1.model, "claude-opus-5-5");
        assert_eq!(
            (first[0].1.cache_write, first[0].1.cache_write_long),
            (4, 3)
        );
        let second = spent(keyed.spent(&result(opus(160, 0.75))));
        assert_eq!((second[0].1.input, second[0].1.cost), (60, Some(0.25)));
        assert!(spent(keyed.spent(&result(opus(160, 0.75)))).is_empty());

        // What was used since the last result, where it says.
        assert!(subscribed.platform.is_none());
        let mut since = result(opus(999, 9.0));
        since["model_usage_since_last_result"] = json!({ "new-model": { "inputTokens": 1,
            "outputTokens": 2, "costUSD": 0.1, "costBasis": "unknown", "provider": "bedrock" } });
        let used = spent(subscribed.spent(&since));
        assert_eq!((used[0].0.as_str(), used[0].1.cost), ("bedrock", None));
        // The platform is known from then on, for a turn that is stopped.
        subscribed.turn = Some(BTreeMap::new());
        assert_eq!(spent(subscribed.stopped())[0].0, "bedrock");
    }

    #[test]
    fn a_stopped_turn_counts_what_was_told_and_says_something_is_missing() {
        let part = |id: &str, model: &str, output: u64| {
            json!({ "id": id, "model": model, "usage": { "input_tokens": 100,
                "cache_read_input_tokens": 50, "output_tokens": output,
                "service_tier": "standard" } })
        };
        let stop = |claude: &mut Claude| -> Vec<Use> {
            let events = claude.stopped().into_iter();
            events
                .map(|e| match e {
                    Event::Spent { used, .. } => used,
                    Event::Done(_) | Event::Text(_) | Event::Step(_) => panic!("only spend"),
                })
                .collect()
        };
        let mut keyed = Claude {
            api_key: true,
            model: "claude-opus-5-5".into(),
            turn: Some(BTreeMap::new()),
            ..Claude::default()
        };
        keyed.note(&part("a", "claude-opus-5-5[1m]", 2));
        keyed.note(&part("a", "claude-opus-5-5[1m]", 8));
        keyed.note(&part("b", "claude-opus-5-5", 3));
        keyed.note(&part("c", "<synthetic>", 0));
        let used = stop(&mut keyed);
        assert_eq!(used.len(), 3);
        assert_eq!((used[0].input, used[0].output), (100, 8));
        assert_eq!(
            (used[1].model.as_str(), used[1].output),
            ("claude-opus-5-5", 3)
        );
        assert!(used[2].is_empty() && used[2].model == "claude-opus-5-5");
        // Of two turns without a result, both; the next result would say it for both.
        let mut cat = Command::new("true").stdin(Stdio::piped()).spawn().unwrap();
        let mut input = cat.stdin.take().unwrap();
        keyed.turn = Some(BTreeMap::new());
        keyed.note(&part("d", "claude-opus-5-5", 1));
        let _ = keyed.begin(&mut input, &"and now?".into());
        keyed.note(&part("e", "claude-opus-5-5", 1));
        assert_eq!(stop(&mut keyed).len(), 3);
        let _ = keyed.begin(&mut input, &"and now?".into());
        keyed.note(&part("f", "claude-opus-5-5", 1));
        let result = json!({ "type": "result", "subtype": "error_during_execution",
            "is_error": true, "modelUsage": { "claude-opus-5-5": { "inputTokens": 100,
                "outputTokens": 9, "costUSD": 0.1 } } });
        let events = keyed.message(&mut input, result).unwrap();
        assert!(matches!(
            &events[..],
            [Event::Spent { .. }, Event::Done(Err(_))]
        ));
        let _ = cat.wait();
        // A result that says nothing of what its messages showed was used.
        let _ = keyed.begin(&mut input, &"and now?".into());
        keyed.note(&part("g", "claude-opus-5-5", 1));
        let result = json!({ "type": "result", "subtype": "error_during_execution",
            "is_error": true, "modelUsage": {} });
        assert_eq!(keyed.message(&mut input, result).unwrap().len(), 3);
        // Once, and not between turns.
        assert!(stop(&mut keyed).is_empty());
        // On a subscription it is no money.
        let mut subscribed = Claude {
            turn: Some(BTreeMap::new()),
            ..Claude::default()
        };
        subscribed.note(&part("a", "claude-opus-5-5", 2));
        assert!(stop(&mut subscribed).is_empty());
    }

    #[test]
    fn what_is_attached_goes_beside_the_text() {
        let message = crate::attachments::given_for_test(true);
        let sent = steering("x", &message)["message"]["content"].clone();
        assert_eq!(sent[0]["type"], "image");
        assert_eq!(sent[0]["source"]["media_type"], "image/png");
        assert_eq!(sent[0]["source"]["data"], "AAAA");
        assert_eq!(sent[1]["type"], "document");
        assert_eq!(sent[1]["source"]["media_type"], PDF);
        assert_eq!(sent[2], json!({ "type": "text", "text": "what is it?" }));
    }
}
