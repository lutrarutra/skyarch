//! `skyarch agent limits` and `skyarch agent spend`: what the agents' plans still allow, and what
//! requests to paid models cost, from the daemon's `ai.skyarch.AgentUsage1` (skyarchd's
//! `bus/usage.rs` says what is in it).

use std::io::Write;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use zbus::blocking::Connection;

const NAME: &str = "ai.skyarch.Agent1";
const PATH: &str = "/ai/skyarch/AgentUsage1";
const INTERFACE: &str = "ai.skyarch.AgentUsage1";
/// The longest a reading is waited for.
const READING_LIMIT: Duration = Duration::from_secs(45);

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// A property, which is JSON.
fn property(bus: &Connection, name: &str) -> Result<Value> {
    let answer = bus
        .call_method(
            Some(NAME),
            PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(INTERFACE, name),
        )
        .map_err(|e| format!("skyarchd doesn't tell the agents' usage ({e}); is it running?"))?;
    let value: zbus::zvariant::OwnedValue = answer.body().deserialize()?;
    let json = String::try_from(value)?;
    Ok(serde_json::from_str(&json)?)
}

/// Calls `method` of the daemon's agents, which takes nothing: `Refresh` or `Reread`.
pub fn tell_agents(method: &str) -> Result<()> {
    let (path, interface) = ("/ai/skyarch/Agents1", "ai.skyarch.Agents1");
    Connection::session()?.call_method(Some(NAME), path, Some(interface), method, &())?;
    Ok(())
}

pub fn limits(refresh: bool, out: &mut impl Write) -> Result<()> {
    let bus = Connection::session()?;
    if refresh {
        bus.call_method(Some(NAME), PATH, Some(INTERFACE), "Refresh", &"")?;
        // The daemon takes the request up at once, and says when no reading is under way.
        let started = Instant::now();
        loop {
            thread::sleep(Duration::from_millis(300));
            let limits = property(&bus, "Limits")?;
            let mut agents = limits.as_array().into_iter().flatten();
            if !agents.any(|a| a["reading"] == true) || started.elapsed() > READING_LIMIT {
                break;
            }
        }
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;
    write!(out, "{}", limits_text(&property(&bus, "Limits")?, now))?;
    Ok(())
}

pub fn spend(out: &mut impl Write) -> Result<()> {
    let bus = Connection::session()?;
    write!(out, "{}", spend_text(&property(&bus, "Spend")?))?;
    Ok(())
}

/// A length of time in its two largest units: `2 h 10 min`, `3 d 4 h`.
fn duration(seconds: i64) -> String {
    let minutes = seconds.max(0) / 60;
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, m) => format!("{m} min"),
        (0, h, 0) => format!("{h} h"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, 0, _) => format!("{d} d"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

/// An amount in its unit: `$12.50`, `300 credits`.
fn amount(value: f64, unit: Option<&str>) -> String {
    match unit {
        Some("USD") => format!("${value:.2}"),
        Some(unit) => format!("{value} {unit}"),
        None => value.to_string(),
    }
}

fn limits_text(agents: &Value, now: i64) -> String {
    let mut text = String::new();
    for agent in agents.as_array().into_iter().flatten() {
        let said = |field: &str| agent[field].as_str();
        text += said("name").unwrap_or("?");
        if let Some(plan) = said("plan") {
            text += &format!(" ({plan})");
        }
        if let Some(read_at) = agent["read_at"].as_i64() {
            text += &format!(", read {} ago", duration(now - read_at));
        }
        text.push('\n');
        if let Some(error) = said("error") {
            text += &format!("  The last reading failed: {error}\n");
        }
        let limits = agent["limits"].as_array().map_or(&[][..], Vec::as_slice);
        for limit in limits {
            text += &format!("  {}\n", limit_text(limit, now));
        }
        if limits.is_empty() {
            text += match said("billing") {
                Some("pay-per-use") => {
                    "  Paid by use, so it has no limits here: see `skyarch agent spend`.\n"
                }
                Some("signed-out") => "  Nobody is signed in.\n",
                Some("subscription") => "  Its plan reports no limits.\n",
                _ => "  Not read yet: `skyarch agent limits --refresh`.\n",
            };
        }
    }
    text
}

fn limit_text(limit: &Value, now: i64) -> String {
    let unit = limit["unit"].as_str();
    let number = |field: &str| limit[field].as_f64();
    let mut parts = Vec::new();
    if let Some(percent) = number("used_percent") {
        parts.push(format!("{percent:.0}% used"));
    }
    match (number("used"), number("max")) {
        (Some(used), Some(max)) => {
            parts.push(format!("{} of {}", amount(used, unit), amount(max, unit)));
        }
        (Some(used), None) => parts.push(format!("{} used", amount(used, unit))),
        _ => {}
    }
    if let Some(left) = number("left") {
        parts.push(format!("{} left", amount(left, unit)));
    }
    if limit["unlimited"] == true {
        parts.push("unlimited".into());
    }
    match limit["state"].as_str() {
        Some("reached") => parts.push("used up".into()),
        Some("near") => parts.push("nearly used up".into()),
        _ if limit["has_reset"] == true => parts.push("has reset since it was read".into()),
        _ if parts.is_empty() => parts.push("how much is used isn't reported".into()),
        _ => {}
    }
    if let Some(resets) = limit["resets_at"].as_i64() {
        parts.push(format!("resets in {}", duration(resets - now)));
    }
    let label = limit["label"].as_str().unwrap_or("?");
    format!("{label:<20} {}", parts.join(", "))
}

/// A total or a model's amount: `about` where it is estimated, and what it leaves out.
fn cost(sum: &Value) -> String {
    let Some(usd) = sum["usd"].as_f64() else {
        return "price unknown".into();
    };
    let about = if sum["estimated"] == true {
        "about "
    } else {
        ""
    };
    let more = if sum["unpriced"] == true {
        ", and more at an unknown price"
    } else {
        ""
    };
    // Cents, or finer when there are none.
    if usd > 0.0 && usd < 0.01 {
        format!("{about}${usd:.4}{more}")
    } else {
        format!("{about}${usd:.2}{more}")
    }
}

fn spend_text(spend: &Value) -> String {
    let models = |total: &str| spend[total]["models"].as_array().cloned();
    if models("all").is_none_or(|m| m.is_empty()) {
        return "No request to a paid model yet. Local models and subscriptions cost nothing by \
                use.\n"
            .into();
    }
    let mut text = String::new();
    let since = spend["since"].as_str().unwrap_or("the start");
    for (total, label) in [
        ("today", "Today".to_owned()),
        ("month", "This month".to_owned()),
        ("all", format!("Since {since}")),
    ] {
        text += &format!("{label}: {}\n", cost(&spend[total]));
        for model in models(total).into_iter().flatten() {
            let said = |field: &str| model[field].as_str().unwrap_or("?");
            let count = |field: &str| model[field].as_u64().unwrap_or(0);
            let cached = count("cache_read");
            let input = count("input") + cached + count("cache_write") + count("cache_write_long");
            text += &format!(
                "  {}/{} ({}): {}; {input} tokens in ({cached} from the cache), {} out\n",
                said("provider"),
                said("model"),
                said("agent"),
                cost(&model),
                count("output"),
            );
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_kind_of_limit_reads_as_a_line() {
        let agents = json!([
            { "name": "Claude Code", "billing": "subscription", "plan": "Claude Team",
              "read_at": 1000, "limits": [
                { "label": "5 hours", "used_percent": 81.6, "state": "near", "resets_at": 1000 + 7800 },
                { "label": "Weekly", "state": "unknown", "has_reset": true },
                { "label": "Extra usage", "used": 12.5, "max": 50, "unit": "USD", "state": "ok" },
                { "label": "Credits", "left": 300, "unit": "credits", "state": "ok" },
                { "label": "Spending cap", "unlimited": true, "used": 4, "unit": "USD" },
                { "label": "Odd" } ] },
            { "name": "Codex", "billing": "pay-per-use", "limits": [] },
            { "name": "New", "billing": "unknown", "error": "it stopped", "limits": [] },
        ]);
        let text = limits_text(&agents, 1000);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "Claude Code (Claude Team), read 0 min ago");
        assert!(lines[1].ends_with("82% used, nearly used up, resets in 2 h 10 min"));
        assert!(lines[2].ends_with("has reset since it was read"));
        assert!(lines[3].ends_with("$12.50 of $50.00"));
        assert!(lines[4].ends_with("300 credits left"));
        assert!(lines[5].ends_with("$4.00 used, unlimited"));
        assert!(lines[6].ends_with("how much is used isn't reported"));
        assert!(lines[8].contains("Paid by use"));
        assert!(lines[10].contains("it stopped") && lines[11].contains("Not read yet"));
        assert!(!text.contains(" 0%"));
    }

    #[test]
    fn an_unknown_price_is_said_not_zero() {
        assert!(spend_text(&json!({})).contains("No request"));
        let sum = |usd: Value, estimated: bool, unpriced: bool| {
            cost(&json!({ "usd": usd, "estimated": estimated, "unpriced": unpriced }))
        };
        assert_eq!(sum(Value::Null, false, true), "price unknown");
        assert_eq!(sum(json!(1.5), true, false), "about $1.50");
        assert_eq!(sum(json!(0.0012), false, false), "$0.0012");
        assert!(sum(json!(1.5), false, true).ends_with("unknown price"));
    }
}
