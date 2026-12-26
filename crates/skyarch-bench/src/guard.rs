//! On the host: whether a run may go on, and what it used of a plan.
//!
//! A benchmark must neither use up the user's plan, nor spend more than they said, nor sign them
//! out. So `cargo xtask bench` asks [`may_go_on`] before each task. It reads the results so far and,
//! for a harness, how its account stood when the run started and after each task.
//!
//! **The sign-in.** Every task starts from a snapshot, the sign-in included. Claude Code and Codex renew it
//! with a token that works once ("the exchange replaces it", Claude Code's documentation; "do not
//! share the same file", Codex's). Renewed in a task, the new token is lost with the revert, and
//! the snapshots keep one that is used up: used again it is refused, and the user signed out. So a
//! run ends before a renewal is due ([`renewed_after`]), and at once when one happened all the same.
//! That holds for every harness that answers in the run, whoever has the next task: the daemon asks
//! each one at its start what it offers, and Codex, for one, renews a sign-in that is due when it lists
//! its models (`AuthManager::auth`, in its source). The bench has those that don't answer turned off
//! (`skyarch agent off`), so their sign-in's age only brings a warning ([`idle`]). A terminal, a
//! timer or an autostart entry may start them all the same: the bench itself looks before each revert
//! whether a sign-in was renewed.
//! Its age is that of the sign-in's file, which isn't opened. Something else may write that file (an
//! MCP server's sign-in is kept in Claude Code's), and then it looks younger than it is: only a
//! sign-in made right before the run is surely as young as it looks.

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::contender::{Contender, harnesses};

/// The share of a plan's window, in percent, at which a run stops unless told otherwise.
pub const MAX_LIMIT: f64 = 50.0;
/// Time kept free before the sign-in is due to be renewed: a task, with the VM's boot, fits in.
const MARGIN: i64 = 20 * MINUTE;
const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
/// Two reset times this close are the same window's: a provider's vary by seconds.
const SAME_RESET: i64 = 10 * MINUTE;

/// How long after its last renewal a harness's sign-in is used, in seconds. Claude Code's is
/// reported to last about 8 hours (undocumented); Codex renews a ChatGPT sign-in after about 8 days.
/// None: not known, so no run can have it answer on a subscription.
fn renewed_after(harness: &str) -> Option<i64> {
    match harness {
        "claude-code" => Some(6 * HOUR),
        "codex" => Some(7 * 24 * HOUR),
        _ => None,
    }
}

/// How a harness's account stood at a time: at a run's start, or after a task.
#[derive(Debug)]
pub struct Reading<'a> {
    /// When, by the host's clock: the VM's goes back with every snapshot, and may be wrong until it
    /// has been set.
    at: i64,
    /// The contender whose task it was; None at a run's start.
    model: Option<&'a str>,
    harness: &'a str,
    /// The account as the daemon tells it; null when it couldn't be read.
    account: &'a Value,
    signed_in_at: Option<i64>,
    /// How long ago that was then, both by the VM's clock.
    signed_in_for: Option<i64>,
}

impl<'a> Reading<'a> {
    fn of(value: &'a Value) -> Option<Reading<'a>> {
        let signed_in_at = value["signed_in_at"].as_i64();
        Some(Reading {
            at: host_time(value)?,
            model: value["model"].as_str(),
            harness: value["agent"].as_str()?,
            account: &value["account"],
            signed_in_at,
            signed_in_for: value["at"].as_i64().zip(signed_in_at).map(|(a, b)| a - b),
        })
    }

    fn paid_by_use(&self) -> bool {
        self.account["billing"] == "pay-per-use"
    }
}

/// When `cargo xtask bench` took down a result or a start, by the host's clock; `at` is the VM's.
fn host_time(value: &Value) -> Option<i64> {
    value["host_at"].as_i64().or(value["at"].as_i64())
}

/// What the harnesses' accounts said at each start of the run in `dir` (`start/*.json`).
pub fn starts(dir: &Path) -> Vec<Value> {
    let mut starts: Vec<Value> = fs::read_dir(dir.join("start"))
        .into_iter()
        .flatten()
        .filter_map(|e| fs::read_to_string(e.ok()?.path()).ok())
        .filter_map(|text| serde_json::from_str(&text).ok())
        .collect();
    starts.sort_by_key(host_time);
    starts
}

/// All readings, in the order they were made.
pub fn readings<'a>(starts: &'a [Value], results: &'a [Value]) -> Vec<Reading<'a>> {
    let mut readings: Vec<Reading<'a>> = starts
        .iter()
        .chain(results)
        .filter_map(Reading::of)
        .collect();
    readings.sort_by_key(|r| (r.at, r.model.is_some()));
    readings
}

/// The tasks begun in the run in `dir`, in order: its `attempts.jsonl`, which `cargo xtask bench`
/// writes. A line says that one began, and another, with the same `n`, how it ended; one without
/// that was cut off. A task that is run again is there again, and what it cost before stays counted.
pub fn attempts(dir: &Path) -> Vec<Attempt> {
    let text = fs::read_to_string(dir.join("attempts.jsonl")).unwrap_or_default();
    let mut attempts: Vec<Attempt> = Vec::new();
    // A line that was cut off itself is a beginning whose task hadn't started, or an end, without
    // which the task counts as cut off.
    for line in text.lines() {
        let Ok(line) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(n) = line["n"].as_u64() else {
            continue;
        };
        if line["began"].is_i64() {
            attempts.push(Attempt {
                n,
                model: line["model"].as_str().unwrap_or("").to_owned(),
                end: None,
            });
        } else if let Some(attempt) = attempts.iter_mut().find(|a| a.n == n) {
            attempt.end = Some(line);
        }
    }
    attempts
}

/// A task given to a contender.
#[derive(Debug)]
pub struct Attempt {
    n: u64,
    /// The contender.
    model: String,
    /// What the result said of it: `spent` (missing when it isn't known), `model_turns`, `planner`,
    /// `agent`.
    end: Option<Value>,
}

/// What a task cost, in dollars.
#[derive(Debug, PartialEq)]
enum Cost {
    /// All of it is known.
    Whole(f64),
    /// This much and more, or nothing is known of it.
    Part(f64),
}

impl Attempt {
    fn cost(&self) -> Cost {
        let Some(spent) = self.end.as_ref().and_then(|end| end.get("spent")) else {
            return Cost::Part(0.0);
        };
        let known = spent["usd"].as_f64();
        if spent.is_null() {
            Cost::Whole(0.0)
        } else if spent["unpriced"] == 0 && known.is_some() {
            Cost::Whole(known.unwrap_or(0.0))
        } else {
            Cost::Part(known.unwrap_or(0.0))
        }
    }

    /// Whether a model answered in it and nothing was billed.
    fn for_nothing(&self) -> bool {
        self.end.as_ref().is_some_and(|end| {
            let turned = match end["planner"].as_str() {
                Some(planner) if end["agent"].is_string() => planner != "grammar",
                _ => end["model_turns"].as_u64().is_some_and(|n| n > 0),
            };
            turned && end.get("spent").is_some_and(Value::is_null)
        })
    }
}

/// The most a run may use.
#[derive(Debug, Clone, Copy)]
pub struct Caps {
    pub dollars: Option<f64>,
    /// In percent, of any window of a subscription's.
    pub limit: f64,
}

/// Whether `next` may have another task at `now`; why not otherwise. `signed_in`: the harnesses
/// with a sign-in that answer in the run, whichever has the next task.
pub fn may_go_on(
    starts: &[Value],
    results: &[Value],
    attempts: &[Attempt],
    next: &Contender,
    signed_in: &[&str],
    caps: Caps,
    now: i64,
) -> Result<(), String> {
    if let Some(most) = caps.dollars {
        let cost =
            cost(attempts, starts).map_err(|why| format!("--max-dollars can't be kept: {why}"))?;
        if cost >= most {
            return Err(format!(
                "the run has cost about ${cost:.2}, and --max-dollars is ${most:.2}"
            ));
        }
    }
    if let Some(harness) = next.harness {
        plan_allows(harness, starts, results, next, caps)?;
    }
    let others = signed_in
        .iter()
        .copied()
        .filter(|h| next.harness != Some(h));
    for harness in next.harness.into_iter().chain(others) {
        sign_in_lasts(harness, starts, results, now)?;
    }
    Ok(())
}

/// Whether the plan of `harness` leaves room for a task of `next`.
fn plan_allows(
    harness: &str,
    starts: &[Value],
    results: &[Value],
    next: &Contender,
    caps: Caps,
) -> Result<(), String> {
    let readings = readings(starts, results);
    let of_harness: Vec<&Reading<'_>> = readings.iter().filter(|r| r.harness == harness).collect();
    let (Some(last), Some(start)) = (
        of_harness.last(),
        of_harness.iter().rev().find(|r| r.model.is_none()),
    ) else {
        return Err(format!("how {harness}'s account stands wasn't read"));
    };
    match last.account["billing"].as_str() {
        Some("pay-per-use") => return Ok(()),
        // Every task starts signed in as the run did, so one that couldn't tell (the VM didn't
        // come up) was paid the same way.
        None if start.paid_by_use() => return Ok(()),
        Some("subscription") => {}
        Some("signed-out") => {
            return Err(format!("{harness}: nobody is signed in any more"));
        }
        _ => return Err(format!("{harness}'s usage limits couldn't be read")),
    }
    within_limits(last.account, next, caps.limit)?;
    if let Some(extra) = beyond_plan(start.account, last.account) {
        return Err(format!(
            "{harness} draws on what the plan has beyond its limits ({extra}), which costs money \
             that --max-dollars doesn't count"
        ));
    }
    Ok(())
}

/// Whether the sign-in of `harness` lasts through another task at `now`.
fn sign_in_lasts(
    harness: &str,
    starts: &[Value],
    results: &[Value],
    now: i64,
) -> Result<(), String> {
    let mut its = starts.iter().rev().filter(|s| s["agent"] == harness);
    let Some(start) = its.next().and_then(Reading::of) else {
        return Err(format!("how {harness}'s account stands wasn't read"));
    };
    if start.paid_by_use() {
        return Ok(());
    }
    let Some(lasts) = renewed_after(harness) else {
        return Err(format!(
            "how long {harness}'s sign-in lasts isn't known, so the run could lose it"
        ));
    };
    let (Some(signed_in), Some(age)) = (start.signed_in_at, start.signed_in_for) else {
        return Err(format!(
            "when {harness}'s sign-in was last renewed isn't known, so the run could lose it"
        ));
    };
    let history = sign_ins(harness, starts, results);
    let used_up = used_up_sign_ins(&history);
    if history
        .iter()
        .rev()
        .take_while(|s| !s.start)
        .any(|s| s.signed_in_at != signed_in)
    {
        return Err(renewed(harness));
    }
    if used_up.contains(&signed_in) {
        return Err(format!(
            "{harness}'s sign-in was renewed in an earlier part of the run, and the VM still has \
             the one from before, which is used up: sign in again in the VM first"
        ));
    }
    let age = age + (now - start.at);
    if age + MARGIN >= lasts {
        return Err(format!(
            "{harness}'s sign-in was renewed {:.1} h ago and is soon due again, which must not \
             happen within a run: go on once it has been renewed in the VM (it is when {harness} is \
             used after that time, or on signing in again)",
            hours(age)
        ));
    }
    Ok(())
}

fn hours(seconds: i64) -> f64 {
    seconds as f64 / HOUR as f64
}

/// What to say, when a run starts or goes on with so many `tasks` left, of the sign-in of a `harness` that
/// doesn't answer in it: that an earlier part of the run used it up, or that it comes due before the run
/// may end, a task taking [`MARGIN`] at most. Neither is a reason not to run: the harness is turned off, and
/// if something else renews its sign-in, the VM isn't reverted.
pub fn idle(
    harness: &str,
    starts: &[Value],
    results: &[Value],
    tasks: usize,
    now: i64,
) -> Option<String> {
    let mut its = starts.iter().rev().filter(|s| s["agent"] == harness);
    let start = its.next().and_then(Reading::of)?;
    if start.paid_by_use() {
        return None;
    }
    let signed_in = start.signed_in_at?;
    if used_up_sign_ins(&sign_ins(harness, starts, results)).contains(&signed_in) {
        return Some(format!(
            "{harness}'s sign-in was renewed in an earlier part of the run, and the VM still has the one \
             from before, which is used up. The run doesn't use {harness} and goes on; sign in again in the \
             VM before you use it"
        ));
    }
    if start.account["billing"] == "signed-out" {
        return None;
    }
    let age = start.signed_in_for? + (now - start.at);
    let left = renewed_after(harness)? - age;
    // One more than the tasks, for the build.
    let length = MARGIN.saturating_mul(i64::try_from(tasks).ok()?.saturating_add(1));
    if left > length {
        return None;
    }
    let when = if left > 0 {
        format!(
            "in about {:.1} h, which may be before the run's end",
            hours(left)
        )
    } else {
        "now".to_owned()
    };
    Some(format!(
        "{harness}'s sign-in was renewed {:.1} h ago and is due again {when}. The run doesn't use \
         {harness} and goes on. Don't use it in the VM meanwhile: if its sign-in is renewed there, the run \
         ends and leaves the VM as it is",
        hours(age)
    ))
}

/// When a harness was signed in to, as seen at a run's start or after a task.
struct SignIn {
    /// When it was seen, by the host's clock.
    at: i64,
    start: bool,
    /// 0 when it was gone.
    signed_in_at: i64,
}

/// The sign-ins of `harness` in the order they were seen. A task's result tells those of every
/// harness in the VM (`sign_ins`), or as it once did only that of the one that answered. So does a note
/// among the starts that is of no agent: how they were after the build.
fn sign_ins(harness: &str, starts: &[Value], results: &[Value]) -> Vec<SignIn> {
    let seen = |value: &Value, start: bool| {
        let signed_in_at = match value["sign_ins"].as_object() {
            Some(all) => all.get(harness).and_then(Value::as_i64).unwrap_or(0),
            None => value["signed_in_at"]
                .as_i64()
                .filter(|_| value["agent"] == harness)?,
        };
        Some(SignIn {
            at: host_time(value)?,
            start,
            signed_in_at,
        })
    };
    let mut sign_ins: Vec<SignIn> = starts
        .iter()
        .filter_map(|s| seen(s, s["agent"].is_string()))
        .chain(results.iter().filter_map(|r| seen(r, false)))
        .collect();
    sign_ins.sort_by_key(|s| (s.at, !s.start));
    sign_ins
}

/// The sign-ins of one harness that a task renewed, by when they were made: the VM went back to them
/// after it, though they work no more.
fn used_up_sign_ins(history: &[SignIn]) -> Vec<i64> {
    let mut start = None;
    let mut used_up = Vec::new();
    for seen in history {
        if seen.start {
            start = Some(seen.signed_in_at);
        } else if let Some(was) = start.filter(|was| *was != seen.signed_in_at) {
            used_up.push(was);
        }
    }
    used_up
}

pub fn renewed(harness: &str) -> String {
    format!(
        "{harness}'s sign-in was renewed during the run, which leaves the one the VM had before used \
         up. Unless the VM is kept as the run left it, sign in again in it, before {harness} finds \
         the old one refused"
    )
}

/// What the tasks begun so far cost, at least as much as they can have: one whose cost isn't wholly
/// known counts as the dearest of the same contender's whose cost is. Without such a one there is no
/// telling.
pub fn cost(attempts: &[Attempt], starts: &[Value]) -> Result<f64, String> {
    let mut total = 0.0;
    for attempt in attempts {
        let known = match attempt.cost() {
            Cost::Whole(usd) => {
                total += usd;
                continue;
            }
            Cost::Part(usd) => usd,
        };
        let same = || attempts.iter().filter(|a| a.model == attempt.model);
        if known == 0.0 && costs_nothing(&attempt.model, same(), starts) {
            continue;
        }
        let whole = same().filter_map(|a| match a.cost() {
            // Nothing billed: the local grammar did it, or it never got to the model.
            Cost::Whole(usd) => Some(usd).filter(|usd| *usd > 0.0),
            Cost::Part(_) => None,
        });
        let Some(dearest) = whole.max_by(f64::total_cmp) else {
            return Err(format!(
                "what a task of {} cost isn't known, nor what one of its tasks costs at most",
                attempt.model
            ));
        };
        total += dearest.max(known);
    }
    Ok(total)
}

/// Whether nothing is billed by use for the contender `model`: it is on a subscription, or its
/// model answered in one of its tasks without a bill, and none had one.
fn costs_nothing<'a>(
    model: &str,
    mut its: impl Iterator<Item = &'a Attempt> + Clone,
    starts: &[Value],
) -> bool {
    let billed = |a: &Attempt| a.end.as_ref().is_some_and(|end| end["spent"].is_object());
    if its.clone().any(billed) {
        return false;
    }
    let harness = Contender::parse(model).ok().and_then(|c| c.harness);
    let subscribed = harness.is_some_and(|harness| {
        let mut last = starts.iter().rev().filter(|s| s["agent"] == harness);
        last.next()
            .is_some_and(|s| s["account"]["billing"] == "subscription")
    });
    subscribed || its.any(Attempt::for_nothing)
}

/// Whether no window of the plan that `next` draws on has `most` percent used.
fn within_limits(account: &Value, next: &Contender, most: f64) -> Result<(), String> {
    let mut known = false;
    for limit in windows(account, next.model.as_deref()) {
        let label = limit["label"].as_str().unwrap_or("a limit");
        if limit["state"] == "reached" {
            return Err(format!("the plan's limit {label:?} is used up"));
        }
        let Some(used) = limit["used_percent"].as_f64() else {
            continue;
        };
        known = true;
        if used >= most {
            return Err(format!(
                "{used:.0}% of the plan's limit {label:?} is used, and the run stops at {most:.0}%"
            ));
        }
    }
    if known {
        Ok(())
    } else {
        Err("how much of the plan's limits is used isn't told".into())
    }
}

/// The words that tell a provider's models apart, whatever stands around them.
const FAMILIES: [&str; 9] = [
    "opus", "sonnet", "haiku", "fable", "mythos", "luna", "sol", "terra", "astra",
];

/// The plan's own limits that requests to `model` count for: another model's don't matter. Names
/// differ (`Opus 5.5` is `claude-opus-5-5`, and `opus`), so a limit is another model's only when both
/// name a family and not the same one. When that isn't clear, it counts.
fn windows<'a>(account: &'a Value, model: Option<&str>) -> Vec<&'a Value> {
    let asked = families(model.unwrap_or(""));
    let matters = |limit: &&Value| {
        let covers = &limit["covers"];
        let whose = match covers["kind"].as_str() {
            Some("model") => families(covers["name"].as_str().unwrap_or("")),
            _ => Vec::new(),
        };
        let another =
            !asked.is_empty() && !whose.is_empty() && !whose.iter().any(|f| asked.contains(f));
        limit["beyond_plan"] != true && !another
    };
    account["limits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(matters)
        .collect()
}

/// The families that `name` names, as words of their own: `claude-opus-5-5`, `Opus 5.5`.
fn families(name: &str) -> Vec<&'static str> {
    let name = name.to_lowercase();
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).collect();
    FAMILIES
        .into_iter()
        .filter(|family| words.contains(family))
        .collect()
}

/// The usage beyond the plan that is being used, by its label: it was drawn on between the readings
/// `before` and `now`. It costs money that nothing here counts.
fn beyond_plan<'a>(before: &Value, now: &'a Value) -> Option<&'a str> {
    let mut limits = now["limits"].as_array().into_iter().flatten();
    let drawn = limits.find(|limit| {
        // Codex counts resets of its windows here too, which cost nothing.
        if limit["beyond_plan"] != true || limit["unit"] == "resets" {
            return false;
        }
        let was = before["limits"].as_array().into_iter().flatten();
        let was = was.clone().find(|w| w["id"] == limit["id"]);
        let amount = |of: &Value, field: &str| of[field].as_f64();
        let rose = |field| {
            let was = was.and_then(|w| amount(w, field)).unwrap_or(0.0);
            amount(limit, field).is_some_and(|is| is > was)
        };
        let left = was.and_then(|w| amount(w, "left"));
        rose("used")
            || rose("used_percent")
            || left
                .zip(amount(limit, "left"))
                .is_some_and(|(was, is)| is < was)
    });
    drawn.map(|limit| limit["label"].as_str().unwrap_or("extra usage"))
}

/// Whether a window of the plan is used up, so that a failure may be the plan's, not the agent's.
pub fn used_up(account: &Value, model: Option<&str>) -> bool {
    windows(account, model)
        .iter()
        .any(|limit| limit["state"] == "reached")
}

/// What a contender's tasks used of one limit, in percent of it.
#[derive(Debug, PartialEq)]
pub struct Used {
    pub label: String,
    pub percent: f64,
    /// How it stood at the end.
    pub last: f64,
}

/// What the tasks of the contender `model` used of its plan's limits: how much each rose from one
/// reading to the next. Whatever else used the plan meanwhile is in it.
pub fn used(readings: &[Reading<'_>], model: &str) -> Vec<Used> {
    let Some(harness) = readings
        .iter()
        .find(|r| r.model == Some(model))
        .map(|r| r.harness)
    else {
        return Vec::new();
    };
    let mut used: Vec<(String, Used)> = Vec::new();
    // Each limit's share and reset when last read.
    let mut before: Vec<(&str, f64, Option<i64>)> = Vec::new();
    for reading in readings.iter().filter(|r| r.harness == harness) {
        let limits = reading.account["limits"].as_array().into_iter().flatten();
        for limit in limits.filter(|l| l["beyond_plan"] != true) {
            let (Some(id), Some(percent)) = (limit["id"].as_str(), limit["used_percent"].as_f64())
            else {
                continue;
            };
            let resets = limit["resets_at"].as_i64();
            let known = before.iter().position(|(known, ..)| *known == id);
            let rose = known.map_or(0.0, |at| {
                let (_, was, reset) = before[at];
                let same = match (reset, resets) {
                    (Some(a), Some(b)) => (a - b).abs() < SAME_RESET,
                    _ => true,
                };
                // It started over in between: what is used now was used since.
                if same && percent >= was {
                    percent - was
                } else {
                    percent
                }
            });
            match known {
                Some(at) => before[at] = (id, percent, resets),
                None => before.push((id, percent, resets)),
            }
            if reading.model != Some(model) {
                continue;
            }
            match used.iter_mut().find(|(known, _)| known == id) {
                Some((_, sum)) => {
                    sum.percent += rose;
                    sum.last = percent;
                }
                None => used.push((
                    id.to_owned(),
                    Used {
                        label: limit["label"].as_str().unwrap_or(id).to_owned(),
                        percent: rose,
                        last: percent,
                    },
                )),
            }
        }
    }
    used.into_iter().map(|(_, used)| used).collect()
}

/// The harnesses whose sign-in was renewed in a task.
pub fn renewals(starts: &[Value], results: &[Value]) -> Vec<&'static str> {
    let by_use = |harness: &str| {
        let mut its = starts.iter().rev().filter(|s| s["agent"] == harness);
        its.next()
            .is_some_and(|s| s["account"]["billing"] == "pay-per-use")
    };
    harnesses()
        .filter(|h| !by_use(h) && !used_up_sign_ins(&sign_ins(h, starts, results)).is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000;
    const CAPS: Caps = Caps {
        dollars: None,
        limit: 80.0,
    };

    fn plan(five_hours: f64, weekly: f64) -> Value {
        json!({ "agent": "claude-code", "billing": "subscription", "limits": [
            { "id": "five_hour", "label": "5 hours", "used_percent": five_hours,
              "resets_at": NOW + HOUR, "state": "ok" },
            { "id": "seven_day", "label": "Weekly", "used_percent": weekly,
              "resets_at": NOW + 50 * HOUR, "state": "ok" },
            { "id": "seven_day_opus", "label": "Weekly (Opus)", "used_percent": 99.0,
              "covers": { "kind": "model", "name": "Opus" }, "state": "near" },
            { "id": "extra", "label": "Extra usage", "used_percent": 100.0, "state": "reached",
              "beyond_plan": true },
        ] })
    }

    fn reading(at: i64, model: Option<&str>, account: Value) -> Value {
        json!({ "at": at, "agent": "claude-code", "model": model, "account": account,
            "signed_in_at": NOW - HOUR })
    }

    fn go_on(starts: &[Value], results: &[Value], name: &str) -> Result<(), String> {
        let next = Contender::parse(name).unwrap();
        may_go_on(starts, results, &[], &next, &[], CAPS, NOW)
    }

    #[test]
    fn a_plan_is_not_used_up() {
        let haiku = "claude-code:haiku";
        let start = [reading(NOW - 100, None, plan(10.0, 20.0))];
        assert_eq!(go_on(&start, &[], haiku), Ok(()));
        // The opus window counts for opus, and when no model is named.
        assert!(go_on(&start, &[], "claude-code:opus").is_err());
        assert!(go_on(&start, &[], "claude-code").is_err());
        // The latest reading decides, whichever of the windows it is.
        let after = |five, week| [reading(NOW - 50, Some(haiku), plan(five, week))];
        assert_eq!(go_on(&start, &after(79.0, 20.0), haiku), Ok(()));
        assert!(
            go_on(&start, &after(80.0, 20.0), haiku)
                .unwrap_err()
                .contains("5 hours")
        );
        assert!(
            go_on(&start, &after(10.0, 95.0), haiku)
                .unwrap_err()
                .contains("Weekly")
        );
        // skyarch's own agent has no plan.
        assert_eq!(go_on(&start, &after(99.0, 99.0), "openai/m"), Ok(()));
    }

    #[test]
    fn a_run_stops_when_it_costs_money_beyond_the_plan() {
        let name = "claude-code:haiku";
        let with = |at: i64, model: Option<&str>, extra: Value| {
            let mut plan = plan(1.0, 1.0);
            plan["limits"][3] = extra;
            reading(at, model, plan)
        };
        let claude = |used: Option<f64>, percent: Option<f64>| {
            json!({ "id": "extra_usage", "label": "Extra usage", "beyond_plan": true,
                "used": used, "used_percent": percent, "unit": "USD" })
        };
        let credits = |left: f64, unit: &str| {
            json!({ "id": "codex:credits", "label": "Credits", "beyond_plan": true,
                "left": left, "unit": unit })
        };
        let goes_on = |before: Value, after: Value| {
            let start = [with(NOW - 100, None, before)];
            go_on(&start, &[with(NOW - 50, Some(name), after)], name)
        };
        // On, and used earlier in the month.
        let earlier = claude(Some(3.0), Some(30.0));
        assert_eq!(goes_on(earlier.clone(), earlier.clone()), Ok(()));
        for (before, after) in [
            (earlier.clone(), claude(Some(3.5), Some(30.0))),
            (earlier, claude(None, Some(31.0))),
            (json!({ "beyond_plan": true }), claude(Some(0.2), None)),
            (credits(12.5, "credits"), credits(12.0, "credits")),
        ] {
            let why = goes_on(before, after).unwrap_err();
            assert!(why.contains("beyond its limits"), "{why}");
        }
        let resets = goes_on(credits(2.0, "resets"), credits(1.0, "resets"));
        assert_eq!(resets, Ok(()));
    }

    #[test]
    fn a_models_own_limit_counts_whatever_it_is_called() {
        let counts = |covers: Value, model: Option<&str>| {
            let account = json!({ "limits": [{ "id": "x", "covers": covers }] });
            windows(&account, model).len() == 1
        };
        let of = |name: &str| json!({ "kind": "model", "name": name });
        for (limit, model) in [
            ("Opus 5.5", "claude-opus-5-5"),
            ("Opus 5.5", "claude-opus-5-5-20261101"),
            ("Opus", "opus"),
            ("opus", "Opus 5"),
            ("claude-opus-5-5", "opus[1m]"),
            ("GPT-6 Luna", "gpt-6-luna"),
            ("GPT-6 Luna", "gpt-6.2_luna"),
            // Not clear whose it is, or which model answers.
            ("Opus", "default"),
            ("Opus", "opusplan"),
            ("Premium models", "claude-opus-5-5"),
            ("Codex Spark", "gpt-6-luna"),
            ("", "haiku"),
        ] {
            assert!(counts(of(limit), Some(model)), "{limit} for {model}");
        }
        for (limit, model) in [
            ("Opus 5.5", "claude-haiku-4-5-20251001"),
            ("Sonnet", "opus"),
            ("GPT-6 Luna", "gpt-6.2-sol"),
        ] {
            assert!(!counts(of(limit), Some(model)), "{limit} for {model}");
        }
        assert!(counts(of("Opus"), None));
        assert!(counts(
            json!({ "kind": "other", "name": "Opus" }),
            Some("haiku")
        ));
        assert!(counts(Value::Null, Some("haiku")));
    }

    #[test]
    fn a_plan_that_cant_be_read_ends_the_run() {
        let name = "claude-code:haiku";
        let start = [reading(NOW - 100, None, plan(1.0, 1.0))];
        assert!(go_on(&[], &[], name).is_err());
        let unread = [reading(NOW - 50, Some(name), Value::Null)];
        assert!(go_on(&start, &unread, name).is_err());
        let mut silent = plan(1.0, 1.0);
        silent["limits"] = json!([]);
        assert!(go_on(&start, &[reading(NOW - 50, Some(name), silent)], name).is_err());
        let out = json!({ "billing": "signed-out", "limits": [] });
        let out = [reading(NOW - 50, Some(name), out)];
        assert!(go_on(&start, &out, name).unwrap_err().contains("signed in"));
        // Paid by use there is nothing to read, and no sign-in to lose.
        let mut key = reading(NOW - 100, None, json!({ "billing": "pay-per-use" }));
        key["signed_in_at"] = Value::Null;
        let key = [key];
        assert_eq!(go_on(&key, &[], name), Ok(()));
        assert_eq!(go_on(&key, &unread, name), Ok(()));
    }

    #[test]
    fn a_run_ends_before_the_sign_in_is_renewed_and_when_it_was() {
        let name = "claude-code:haiku";
        let mut start = [reading(NOW - 100, None, plan(1.0, 1.0))];
        assert_eq!(go_on(&start, &[], name), Ok(()));
        let mut result = [reading(NOW - 50, Some(name), plan(1.0, 1.0))];
        assert!(renewals(&start, &result).is_empty());
        result[0]["signed_in_at"] = json!(NOW - 60);
        let why = go_on(&start, &result, name).unwrap_err();
        assert!(why.contains("renewed during the run"), "{why}");
        assert_eq!(renewals(&start, &result), ["claude-code"]);
        // Going on later wants a new sign-in: the VM went back to the one that is used up.
        let mut again = reading(NOW - 10, None, plan(1.0, 1.0));
        let resumed = |again: &Value| go_on(&[start[0].clone(), again.clone()], &result, name);
        let why = resumed(&again).unwrap_err();
        assert!(why.contains("sign in again in the VM first"), "{why}");
        again["signed_in_at"] = json!(NOW - 20);
        assert_eq!(resumed(&again), Ok(()));
        start[0]["signed_in_at"] = json!(NOW - 6 * HOUR);
        assert!(go_on(&start, &[], name).unwrap_err().contains("due again"));
        start[0]["signed_in_at"] = Value::Null;
        assert!(go_on(&start, &[], name).is_err());
        // A ChatGPT sign-in lasts for days.
        start[0]["agent"] = json!("codex");
        start[0]["signed_in_at"] = json!(NOW - 3 * 24 * HOUR);
        assert_eq!(go_on(&start, &[], "codex:gpt-6-luna"), Ok(()));
    }

    #[test]
    fn a_harness_that_answers_keeps_its_sign_in_in_the_others_tasks_too() {
        let own = Contender::parse("openai/m").unwrap();
        let goes_on = |starts: &[Value], results: &[Value], signed_in: &[&str], now: i64| {
            may_go_on(starts, results, &[], &own, signed_in, CAPS, now)
        };
        // Nothing of its plan matters when another answers, only its sign-in.
        let start = [reading(NOW - 100, None, plan(99.0, 99.0))];
        let both = ["claude-code"];
        assert_eq!(goes_on(&start, &[], &both, NOW), Ok(()));
        let due = goes_on(&start, &[], &both, NOW + 5 * HOUR).unwrap_err();
        assert!(due.contains("due again"), "{due}");
        assert_eq!(goes_on(&start, &[], &[], NOW + 5 * HOUR), Ok(()));
        assert!(goes_on(&start, &[], &["codex"], NOW).is_err());
        // A task of skyarch's own agent, in which the daemon's asking renewed it, or lost it.
        let task = |sign_ins: Value| {
            [json!({ "at": NOW - 50, "model": "openai/m", "sign_ins": sign_ins })]
        };
        let kept = task(json!({ "claude-code": NOW - HOUR, "codex": 5 }));
        assert_eq!(goes_on(&start, &kept, &both, NOW), Ok(()));
        assert!(renewals(&start, &kept).is_empty());
        for changed in [json!({ "claude-code": NOW - 60 }), json!({})] {
            let changed = task(changed);
            let why = goes_on(&start, &changed, &both, NOW).unwrap_err();
            assert!(why.contains("renewed during the run"), "{why}");
            assert_eq!(renewals(&start, &changed), ["claude-code"]);
        }
        // Also when a later task doesn't tell.
        let mut later = task(json!({ "claude-code": NOW - 60 })).to_vec();
        later.push(json!({ "at": NOW - 20, "model": "openai/m" }));
        assert!(goes_on(&start, &later, &both, NOW).is_err());
    }

    #[test]
    fn a_harness_of_unknown_lifetime_answers_only_when_paid_by_use() {
        for known in harnesses().filter(|h| !["claude-code", "codex"].contains(h)) {
            assert_eq!(
                renewed_after(known),
                None,
                "{known}: only a lifetime that is known"
            );
        }
        let mut start = [reading(NOW - 100, None, plan(1.0, 1.0))];
        start[0]["agent"] = json!("new-one");
        let why = sign_in_lasts("new-one", &start, &[], NOW).unwrap_err();
        assert!(why.contains("isn't known"), "{why}");
        assert_eq!(idle("new-one", &start, &[], 9, NOW + 50 * HOUR), None);
        start[0]["account"] = json!({ "billing": "pay-per-use" });
        assert_eq!(sign_in_lasts("new-one", &start, &[], NOW), Ok(()));
    }

    #[test]
    fn a_harness_that_doesnt_answer_only_brings_a_warning() {
        let own = Contender::parse("openai/m").unwrap();
        // Turned off or removed: only the file is still there.
        let mut start = [reading(NOW - 100, None, Value::Null)];
        let warned = |start: &[Value], tasks, now| idle("claude-code", start, &[], tasks, now);
        let later = NOW + 40 * HOUR;
        assert_eq!(may_go_on(&start, &[], &[], &own, &[], CAPS, later), Ok(()));
        let old = warned(&start, 1, later).unwrap();
        assert!(
            old.contains("renewed 41.0 h ago and is due again now"),
            "{old}"
        );
        assert!(old.contains("leaves the VM as it is"), "{old}");
        // An hour old, it lasts for five more: through 13 tasks and the build, but not surely more.
        assert_eq!(warned(&start, 13, NOW), None);
        let long = warned(&start, 15, NOW).unwrap();
        assert!(
            long.contains("in about 5.0 h, which may be before"),
            "{long}"
        );
        assert_eq!(idle("codex", &start, &[], 100, later), None);
        for billing in ["pay-per-use", "signed-out"] {
            start[0]["account"] = json!({ "billing": billing });
            assert_eq!(warned(&start, 1, later), None, "{billing}");
        }
    }

    #[test]
    fn a_sign_in_used_up_earlier_is_told_though_its_harness_doesnt_answer() {
        let first = reading(NOW - 3000, None, plan(1.0, 1.0));
        let renewed = json!({ "claude-code": NOW - 2900 });
        let task = [json!({ "at": NOW - 2800, "model": "openai/m", "sign_ins": renewed })];
        // The same after the build, before any task: noted among the starts, without an agent.
        let built = json!({ "at": NOW - 2800, "host_at": NOW - 2800, "sign_ins": renewed });
        // The VM was put back, and the run goes on; the harness may have found out already.
        for account in [plan(1.0, 1.0), json!({ "billing": "signed-out" })] {
            let mut again = reading(NOW - 100, None, account);
            let starts = [first.clone(), again.clone()];
            let told = idle("claude-code", &starts, &task, 1, NOW).unwrap();
            assert!(told.contains("used up"), "{told}");
            let starts = [first.clone(), built.clone(), again.clone()];
            assert_eq!(idle("claude-code", &starts, &[], 1, NOW), Some(told));
            // Signed in again since, or the VM was kept.
            again["signed_in_at"] = json!(NOW - 200);
            let starts = [first.clone(), again];
            assert_eq!(idle("claude-code", &starts, &task, 1, NOW), None);
        }
        // For one that answers it is a reason not to go on, as ever.
        let starts = [first, built, reading(NOW - 100, None, plan(1.0, 1.0))];
        let refused = go_on(&starts, &[], "claude-code:haiku").unwrap_err();
        assert!(refused.contains("used up"), "{refused}");
    }

    #[test]
    fn the_hosts_clock_orders_the_readings() {
        let name = "claude-code:haiku";
        let at = |host: i64, vm: i64, mut reading: Value| {
            reading["host_at"] = json!(host);
            reading["at"] = json!(vm);
            reading["signed_in_at"] = json!(vm - HOUR);
            reading
        };
        // The VM's clock is three hours ahead at the start, and a week behind after the last task.
        let start = [at(
            NOW - 200,
            NOW + 3 * HOUR,
            reading(0, None, plan(1.0, 1.0)),
        )];
        let mut results = [
            at(
                NOW - 50,
                NOW - 168 * HOUR,
                reading(0, Some(name), plan(90.0, 1.0)),
            ),
            at(NOW - 100, NOW, reading(0, Some(name), plan(5.0, 1.0))),
        ];
        for result in &mut results {
            result["signed_in_at"] = start[0]["signed_in_at"].clone();
        }
        let why = go_on(&start, &results, name).unwrap_err();
        assert!(why.contains("90%"), "{why}");
        let used = used(&readings(&start, &results), name);
        assert_eq!((used[0].percent, used[0].last), (89.0, 90.0));
        // The sign-in is an hour old by the VM's clock, whatever the host's says.
        assert_eq!(go_on(&start, &[], name), Ok(()));
        let later = may_go_on(
            &start,
            &[],
            &[],
            &Contender::parse(name).unwrap(),
            &[],
            CAPS,
            NOW + 5 * HOUR,
        );
        assert!(later.unwrap_err().contains("6.1 h ago"));
    }

    /// The attempts of the contender `model`, by what each one's end says; None: it was cut off.
    fn tried(model: &str, ends: &[Option<Value>]) -> Vec<Attempt> {
        let attempt = |(n, end): (usize, &Option<Value>)| Attempt {
            n: n as u64,
            model: model.to_owned(),
            end: end.clone(),
        };
        ends.iter().enumerate().map(attempt).collect()
    }

    fn billed(usd: Option<f64>, unpriced: u64) -> Option<Value> {
        Some(json!({ "spent": { "usd": usd, "unpriced": unpriced }, "model_turns": 1 }))
    }

    #[test]
    fn a_run_ends_at_the_dollars_it_may_cost() {
        let own = Contender::parse("openai/m").unwrap();
        let within = |ends: &[Option<Value>], most: f64| {
            let caps = Caps {
                dollars: Some(most),
                ..CAPS
            };
            may_go_on(&[], &[], &tried("openai/m", ends), &own, &[], caps, NOW).is_ok()
        };
        let two = [
            billed(Some(0.2), 0),
            billed(Some(0.3), 0),
            // By the grammar.
            Some(json!({ "spent": null, "model_turns": 0 })),
        ];
        assert!(within(&two, 0.6));
        assert!(!within(&two, 0.5));
        assert!(within(&[], 0.01));
    }

    #[test]
    fn a_task_of_unknown_cost_counts_as_the_dearest_known() {
        let cost = |ends: &[Option<Value>]| cost(&tried("openai/m", ends), &[]);
        let about = |ends: &[Option<Value>], usd: f64| {
            let cost = cost(ends).unwrap();
            assert!((cost - usd).abs() < 1e-9, "{cost}, not {usd}");
        };
        let failed = Some(json!({ "model_turns": null }));
        // Partly priced, failed without a word of the cost, and cut off.
        let known = [billed(Some(0.1), 0), billed(Some(0.3), 0)];
        for unknown in [billed(Some(0.05), 1), billed(None, 1), failed.clone(), None] {
            about(&[&known[..], std::slice::from_ref(&unknown)].concat(), 0.7);
            // It is no measure of itself, and what the grammar did for nothing is none either.
            let grammar = Some(json!({ "spent": null, "model_turns": 0 }));
            assert!(cost(std::slice::from_ref(&unknown)).is_err(), "{unknown:?}");
            assert!(cost(&[unknown.clone(), grammar]).is_err(), "{unknown:?}");
        }
        // It cost more than the dearest already.
        about(&[&known[..], &[billed(Some(0.5), 1)]].concat(), 0.9);
        // Another contender's costs say nothing.
        let mut both = tried("openai/m", &known);
        both.extend(tried("openai/n", &[None]));
        assert!(super::cost(&both, &[]).is_err());
    }

    #[test]
    fn a_failed_task_costs_nothing_where_nothing_is_billed() {
        let answered = Some(json!({ "spent": null, "model_turns": 3 }));
        let local = tried("host/m", &[answered, None]);
        assert_eq!(cost(&local, &[]), Ok(0.0));
        let harness = tried("claude-code:haiku", &[None]);
        let start = |billing: &str| {
            let mut start = reading(NOW, None, json!({ "billing": billing }));
            start["model"] = Value::Null;
            [start]
        };
        assert_eq!(cost(&harness, &start("subscription")), Ok(0.0));
        assert!(cost(&harness, &start("pay-per-use")).is_err());
        assert!(cost(&harness, &[]).is_err());
    }

    #[test]
    fn the_attempts_of_a_run_are_read_with_those_cut_off_and_run_again() {
        let dir = std::env::temp_dir().join(format!("bench-attempts-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert!(attempts(&dir).is_empty());
        let lines = [
            r#"{"n":1,"began":100,"model":"openai/m","task":"a"}"#,
            r#"{"n":1,"ended":160,"spent":{"usd":0.25,"unpriced":0}}"#,
            r#"{"n":2,"began":200,"model":"openai/m","task":"b"}"#,
            r#"{"n":2,"ended":2"#,
            r#"{"n":3,"began":300,"model":"openai/m","task":"b"}"#,
            r#"{"n":3,"ended":360,"spent":{"usd":0.5,"unpriced":0}}"#,
        ];
        fs::write(dir.join("attempts.jsonl"), lines.join("\n")).unwrap();
        let read = attempts(&dir);
        let costs: Vec<Cost> = read.iter().map(Attempt::cost).collect();
        assert_eq!(
            costs,
            [Cost::Whole(0.25), Cost::Part(0.0), Cost::Whole(0.5)]
        );
        assert_eq!(cost(&read, &[]), Ok(1.25));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_a_run_used_of_a_plan_is_how_much_its_limits_rose() {
        let (haiku, opus) = ("claude-code:haiku", "claude-code:opus");
        let start = [reading(1, None, plan(10.0, 20.0))];
        // It resets before the last one.
        let mut reset = plan(3.0, 23.0);
        reset["limits"][0]["resets_at"] = json!(NOW + 6 * HOUR);
        let results = [
            reading(2, Some(haiku), plan(12.0, 20.0)),
            reading(3, Some(opus), plan(20.0, 21.0)),
            reading(4, Some(haiku), Value::Null),
            reading(5, Some(haiku), reset),
        ];
        let readings = readings(&start, &results);
        let of = |model: &str| -> Vec<(String, f64, f64)> {
            used(&readings, model)
                .into_iter()
                .take(2)
                .map(|u| (u.label, u.percent, u.last))
                .collect()
        };
        assert_eq!(
            of(haiku),
            [("5 hours".into(), 5.0, 3.0), ("Weekly".into(), 2.0, 23.0)]
        );
        assert_eq!(
            of(opus),
            [("5 hours".into(), 8.0, 20.0), ("Weekly".into(), 1.0, 21.0)]
        );
        assert!(used(&readings, "openai/m").is_empty());
    }
}
