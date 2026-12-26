//! In the VM: having an agent answer, what its plan still allows, and what a run cost.
//!
//! Everything comes from the daemon (`ai.skyarch.Agents1`, `ai.skyarch.AgentUsage1`, the spend it
//! writes down). A harness's credentials are never read.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use skyarch_models::agents;
use zbus::blocking::{Connection, Proxy};

use crate::contender::Contender;

const NAME: &str = "ai.skyarch.Agent1";
/// How long the daemon's own asking of the agents, after a choice changed, is left to finish: it
/// starts each harness once, which would slow the task down.
const ASKING: Duration = Duration::from_secs(5);
/// How long a reading of all limits is waited for: the daemon makes one every two minutes at most.
const READING: Duration = Duration::from_secs(150);

fn daemon(bus: &Connection) -> zbus::Result<Proxy<'static>> {
    Proxy::new(bus, NAME, "/ai/skyarch/Agents1", "ai.skyarch.Agents1")
}

/// Has the daemon read the choices, once they were changed in the catalog.
pub fn reread(bus: &Connection) -> Result<(), String> {
    daemon(bus)
        .and_then(|agents| agents.call_method("Reread", &()))
        .map(drop)
        .map_err(|e| format!("skyarchd on the bus: {e}"))
}

fn usage(bus: &Connection) -> zbus::Result<Proxy<'static>> {
    Proxy::new(
        bus,
        NAME,
        "/ai/skyarch/AgentUsage1",
        "ai.skyarch.AgentUsage1",
    )
}

/// Seconds since 1970.
pub fn now() -> i64 {
    seconds(SystemTime::now())
}

fn seconds(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The agent chats answer with by default, once the daemon has read the choice.
pub fn default_agent(bus: &Connection) -> Result<String, String> {
    let agents = daemon(bus).map_err(|e| format!("session bus: {e}"))?;
    let listed: String = agents
        .get_property("Agents")
        .map_err(|e| format!("skyarchd on the bus: {e}"))?;
    if listed == "[]" {
        return Err("the daemon hasn't listed its agents yet".into());
    }
    agents
        .get_property("DefaultAgent")
        .map_err(|e| format!("skyarchd on the bus: {e}"))
}

/// What the daemon lists of `agent`.
fn entry(bus: &Connection, agent: &str) -> Result<Value, String> {
    let listed: String = daemon(bus)
        .and_then(|a| a.get_property("Agents"))
        .map_err(|e| format!("skyarchd on the bus: {e}"))?;
    let listed: Value = serde_json::from_str(&listed).unwrap_or_default();
    listed
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["id"] == agent)
        .cloned()
        .ok_or_else(|| format!("the daemon hasn't asked {agent} yet"))
}

/// Whether the harness `agent` could answer now.
pub fn harness_ready(bus: &Connection, agent: &str) -> Result<(), String> {
    able(&entry(bus, agent)?)
}

fn able(entry: &Value) -> Result<(), String> {
    let name = entry["name"].as_str().unwrap_or("the agent");
    if entry["installed"] != true {
        return Err(format!("{name} isn't installed"));
    }
    if let Some(error) = entry["error"].as_str() {
        return Err(format!("{name}: {error}"));
    }
    if entry["signed_in"] == false {
        return Err(format!("{name}: nobody is signed in"));
    }
    Ok(())
}

/// Whether the daemon says of each of `harnesses` that it is turned off or not installed: then it
/// doesn't start it.
pub fn left_alone(bus: &Connection, harnesses: &[&str]) -> Result<(), String> {
    for harness in harnesses {
        if !is_left_alone(&entry(bus, harness)?) {
            return Err(format!("the daemon still starts {harness}"));
        }
    }
    Ok(())
}

fn is_left_alone(entry: &Value) -> bool {
    entry["off"] == true || entry["installed"] == false
}

/// Makes `contender` the one that answers, and checks that it is: `ready` has found its agent able
/// to answer before.
pub fn select(bus: &Connection, contender: &Contender) -> Result<(), String> {
    let id = contender.agent();
    let model = contender.model.as_deref().unwrap_or("");
    let effort = contender.effort.as_deref().unwrap_or("");
    let own = contender.harness.is_none();
    // For skyarch's own agent without an effort, only its model and that it answers count.
    let plain = own && effort.is_empty();
    let entry = entry(bus, id)?;
    if !plain {
        offered(&entry, contender)?;
    }
    // In the catalog, as `skyarch agent use` does: over the bus only the settings and the shell choose.
    let paths = skyarch_models::Paths::user().map_err(|e| e.to_string())?;
    let given = |value: &str| Some(value.to_owned()).filter(|value| !value.is_empty());
    let mut changed = false;
    if !plain && !has_defaults(&entry, model, effort) {
        let (model, effort) = (given(model), given(effort));
        agents::set_defaults(&paths, id, model.as_deref(), effort.as_deref())
            .map_err(|e| format!("{}: {e}", contender.name))?;
        changed = true;
    }
    if default_agent(bus)? != id {
        agents::choose(&paths, id).map_err(|e| format!("{}: {e}", contender.name))?;
        changed = true;
    }
    if !changed {
        return Ok(());
    }
    reread(bus)?;
    let until = Instant::now() + Duration::from_secs(60);
    while default_agent(bus)? != id
        || !(plain || has_defaults(&self::entry(bus, id)?, model, effort))
    {
        if Instant::now() >= until {
            return Err(format!(
                "asked for {}, but the daemon doesn't have it as the default",
                contender.name
            ));
        }
        thread::sleep(Duration::from_millis(300));
    }
    thread::sleep(ASKING);
    Ok(())
}

fn has_defaults(entry: &Value, model: &str, effort: &str) -> bool {
    let is = |field: &str, wanted: &str| entry["defaults"][field].as_str().unwrap_or("") == wanted;
    is("model", model) && is("effort", effort)
}

/// Whether the agent offers the model and the effort: a misspelt one would cost a run of failures.
fn offered(entry: &Value, contender: &Contender) -> Result<(), String> {
    let name = entry["name"].as_str().unwrap_or(contender.agent());
    let models = entry["models"].as_array().map_or(&[][..], Vec::as_slice);
    let id = |m: &Value| m["id"].as_str().unwrap_or("").to_owned();
    let found: Vec<&Value> = match contender.model.as_deref() {
        None => models.iter().filter(|m| m["default"] == true).collect(),
        Some(wanted) => {
            let exact: Vec<&Value> = models.iter().filter(|m| id(m) == wanted).collect();
            // Claude Code also takes a family's name (`haiku`) and lists its models by longer ones.
            if exact.is_empty() && contender.harness == Some("claude-code") {
                let wanted = wanted.to_lowercase();
                let says = |m: &&Value| {
                    let shown = m["name"].as_str().unwrap_or("");
                    format!("{} {shown}", id(m))
                        .to_lowercase()
                        .contains(&wanted)
                };
                models.iter().filter(says).collect()
            } else {
                exact
            }
        }
    };
    if found.is_empty() && contender.model.is_some() {
        let ids: Vec<String> = models.iter().map(id).collect();
        return Err(format!(
            "{name} doesn't offer {}: it has {}",
            contender.model.as_deref().unwrap_or(""),
            if ids.is_empty() {
                "none".into()
            } else {
                ids.join(", ")
            }
        ));
    }
    let Some(effort) = contender.effort.as_deref() else {
        return Ok(());
    };
    let takes = |m: &&&Value| {
        let mut efforts = m["efforts"].as_array().into_iter().flatten();
        efforts.any(|e| e == effort)
    };
    match found.iter().find(takes) {
        Some(_) => Ok(()),
        None => Err(format!(
            "{name} doesn't offer the effort {effort} for that model"
        )),
    }
}

/// How `harness`'s account stands (its entry of the bus's `Limits`), read at `since` or later.
/// After a turn its own session reads the limits, so that is waited for before asking for a
/// reading: `turned`.
pub fn limits(bus: &Connection, harness: &str, since: i64, turned: bool) -> Result<Value, String> {
    let usage = usage(bus).map_err(|e| format!("session bus: {e}"))?;
    let started = Instant::now();
    let own_reading = Duration::from_secs(if turned { 6 } else { 0 });
    loop {
        let account = account(&usage, harness)?;
        if read_since(&account, since) && account["reading"] != true {
            return Ok(account);
        }
        if started.elapsed() > READING {
            return Err(match account["error"].as_str() {
                Some(e) => format!("its limits couldn't be read: {e}"),
                None => "its limits couldn't be read".into(),
            });
        }
        // The daemon reads at most every so often, however often it is asked.
        if started.elapsed() >= own_reading && account["reading"] != true {
            usage
                .call_method("Refresh", &(harness,))
                .map_err(|e| format!("its limits couldn't be read: {e}"))?;
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// Whether all of `account` was read at `since` or later. During a turn a provider tells only the
/// limits that moved, and the account's own time is the newest of them: each has its own.
fn read_since(account: &Value, since: i64) -> bool {
    let fresh = |of: &Value| of["read_at"].as_i64().is_some_and(|at| at >= since);
    let mut limits = account["limits"].as_array().into_iter().flatten();
    fresh(account) && limits.all(fresh)
}

fn account(usage: &Proxy<'_>, harness: &str) -> Result<Value, String> {
    let limits: String = usage
        .get_property("Limits")
        .map_err(|e| format!("the daemon doesn't tell usage limits: {e}"))?;
    let limits: Value = serde_json::from_str(&limits).unwrap_or_default();
    Ok(limits
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["agent"] == harness)
        .cloned()
        .unwrap_or_default())
}

/// Where the daemon writes down what paid requests cost, and how much is there now.
pub fn spend_so_far(state: Option<&Path>) -> Option<(PathBuf, u64)> {
    let path = state?.join("spend.jsonl");
    let length = fs::metadata(&path).map_or(0, |m| m.len());
    Some((path, length))
}

/// What the uses in `lines` of the daemon's spend file add up to; null when there are none. `usd`
/// leaves out those whose price isn't known, `unpriced` of them.
pub fn spent(lines: &str) -> Value {
    let (mut requests, mut unpriced, mut sent, mut written) = (0, 0, 0, 0);
    let mut usd = None;
    for line in lines.lines() {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let count = |field: &str| record[field].as_u64().unwrap_or(0);
        requests += 1;
        sent += ["input", "cache_read", "cache_write", "cache_write_long"]
            .into_iter()
            .map(count)
            .sum::<u64>();
        written += count("output");
        match record["usd"].as_f64() {
            Some(amount) => usd = Some(usd.unwrap_or(0.0) + amount),
            None => unpriced += 1,
        }
    }
    if requests == 0 {
        return Value::Null;
    }
    json!({
        "usd": usd,
        "requests": requests,
        "unpriced": unpriced,
        "sent": sent,
        "written": written,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude() -> Value {
        json!({ "id": "claude-code", "name": "Claude Code", "installed": true, "signed_in": true,
            "models": [
                { "id": "default", "name": "Default (recommended)", "default": true,
                  "efforts": ["low", "high"] },
                { "id": "claude-haiku-4-5-20251001", "name": "Haiku 4.5", "efforts": [] },
            ],
            "defaults": { "model": null, "effort": "low" } })
    }

    #[test]
    fn only_what_the_agent_offers_is_run() {
        let offers = |name: &str| offered(&claude(), &Contender::parse(name).unwrap());
        assert_eq!(offers("claude-code"), Ok(()));
        assert_eq!(offers("claude-code@low"), Ok(()));
        assert!(offers("claude-code@max").is_err());
        assert_eq!(offers("claude-code:haiku"), Ok(()));
        assert!(offers("claude-code:haiku@low").is_err());
        assert!(
            offers("claude-code:hiaku")
                .unwrap_err()
                .contains("claude-haiku-4-5")
        );
        // Another agent's models go by their whole name.
        let mut codex = claude();
        codex["models"] = json!([{ "id": "gpt-6-luna", "name": "GPT-6 Luna", "efforts": [] }]);
        assert!(offered(&codex, &Contender::parse("codex:gpt-6").unwrap()).is_err());
        assert!(offered(&codex, &Contender::parse("codex:gpt-6-luna").unwrap()).is_ok());
    }

    #[test]
    fn the_defaults_are_compared_whole() {
        assert!(has_defaults(&claude(), "", "low"));
        assert!(!has_defaults(&claude(), "", ""));
        assert!(!has_defaults(&claude(), "opus", "low"));
    }

    #[test]
    fn a_harness_answers_once_installed_and_signed_in() {
        assert_eq!(able(&claude()), Ok(()));
        for (field, value) in [
            ("installed", json!(false)),
            ("signed_in", json!(false)),
            ("error", json!("it stopped")),
        ] {
            let mut entry = claude();
            entry[field] = value;
            assert!(able(&entry).is_err(), "{field}");
        }
    }

    #[test]
    fn a_harness_is_left_alone_when_the_daemon_says_so() {
        // One that doesn't know the setting lists it as ever.
        assert!(!is_left_alone(&claude()));
        let mut off = claude();
        off["off"] = json!(true);
        assert!(is_left_alone(&off));
        assert!(is_left_alone(&json!({ "id": "codex", "installed": false })));
        assert!(!is_left_alone(&json!({ "id": "codex" })));
    }

    #[test]
    fn every_limit_must_have_been_read_anew() {
        let account = |own: i64, limits: &[i64]| {
            let limits: Vec<Value> = limits.iter().map(|at| json!({ "read_at": at })).collect();
            json!({ "read_at": own, "limits": limits })
        };
        assert!(read_since(&account(100, &[100, 100]), 100));
        assert!(read_since(&account(100, &[]), 100));
        // Only the one that moved in the turn.
        assert!(!read_since(&account(100, &[100, 40]), 100));
        assert!(!read_since(&account(99, &[99]), 100));
        let unsaid = json!({ "read_at": 100, "limits": [{ "used_percent": 1.0 }] });
        assert!(!read_since(&unsaid, 100));
        assert!(!read_since(&Value::Null, 0));
    }

    #[test]
    fn what_was_spent_is_added_up() {
        let lines = [
            r#"{"time":1,"agent":"codex","provider":"openai","model":"m","input":100,"cache_read":900,"output":20,"usd":0.25}"#,
            r#"{"time":2,"agent":"codex","provider":"openai","model":"m","input":10,"output":5,"usd":0.5,"estimated":true}"#,
            r#"{"time":3,"agent":"codex","provider":"openai","model":"m"}"#,
            "{cut off",
        ]
        .join("\n");
        assert_eq!(
            spent(&lines),
            json!({ "usd": 0.75, "requests": 3, "unpriced": 1, "sent": 1010, "written": 25 })
        );
        assert_eq!(spent(""), Value::Null);
        assert_eq!(spent(r#"{"time":3,"model":"m"}"#)["usd"], Value::Null);
    }
}
