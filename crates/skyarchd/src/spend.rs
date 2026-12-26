//! What the agents' requests to paid models cost, in US dollars.
//!
//! One line of JSON for each use, added to `$XDG_STATE_HOME/skyarch/spend.jsonl` as it happens:
//! when, which agent, provider and model, the tokens, the amount, and the chat. Nothing of what was
//! said. Only the user can read it. The totals are counted from it when the daemon starts.
//!
//! An amount is the provider's own when it reports one, otherwise an estimate from its list prices
//! (`skyarch_models::prices`), fixed when the request is made. A request whose price isn't known
//! has no amount: its tokens count, and the totals say that they leave it out. Local models and
//! subscriptions cost nothing by use, and aren't here.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use skyarch_model::Use;

/// A chat is listed for this long after its last paid request.
const CHAT_KEPT: i64 = 24 * 60 * 60;

/// One use, as the file has it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// Seconds since 1970.
    pub time: i64,
    /// The agent's ID: `skyarch`, `claude-code`.
    pub agent: String,
    pub provider: String,
    pub model: String,
    #[serde(flatten)]
    pub tokens: Tokens,
    /// None: the price isn't known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd: Option<f64>,
    /// The amount is computed from list prices, not the provider's own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub estimated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
}

/// Token counts; the first four are the prompt's, apart from each other.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub input: u64,
    pub cache_read: u64,
    /// Written to the cache, for its short and its longer lifetime.
    pub cache_write: u64,
    pub cache_write_long: u64,
    /// Reasoning included.
    pub output: u64,
    pub reasoning: u64,
}

impl Record {
    /// A use of `agent`'s at `provider`: with the amount the provider reports, else an estimate.
    /// `estimated`: the amount in `used` is itself one. An empty use is one nobody told anything
    /// about, such as the rest of a turn that was stopped: its price isn't known.
    pub fn new(
        time: i64,
        agent: &str,
        provider: &str,
        used: Use,
        estimated: bool,
        chat: Option<String>,
    ) -> Record {
        let reported = used.cost;
        let estimate = || skyarch_models::prices::estimate(provider, &used);
        let usd = reported.or_else(|| (!used.is_empty()).then(estimate).flatten());
        Record {
            time,
            agent: agent.to_owned(),
            provider: provider.to_owned(),
            tokens: Tokens {
                input: used.input,
                cache_read: used.cache_read,
                cache_write: used.cache_write,
                cache_write_long: used.cache_write_long,
                output: used.output,
                reasoning: used.reasoning,
            },
            usd,
            estimated: reported.is_none() || estimated,
            model: used.model,
            chat,
        }
    }
}

/// Uses added up.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Sum {
    tokens: Tokens,
    /// The amounts known.
    usd: f64,
    /// Whether any use has a known amount, and any hasn't.
    priced: bool,
    unpriced: bool,
    estimated: bool,
}

impl Sum {
    fn add(&mut self, other: &Sum) {
        let (sum, more) = (&mut self.tokens, &other.tokens);
        sum.input += more.input;
        sum.cache_read += more.cache_read;
        sum.cache_write += more.cache_write;
        sum.cache_write_long += more.cache_write_long;
        sum.output += more.output;
        sum.reasoning += more.reasoning;
        self.usd += other.usd;
        self.priced |= other.priced;
        self.unpriced |= other.unpriced;
        self.estimated |= other.estimated;
    }

    fn json(&self) -> Value {
        let mut json = serde_json::to_value(self.tokens).unwrap_or_default();
        // Nothing used is $0; only uses of unknown price have no amount.
        json["usd"] = if self.unpriced && !self.priced {
            Value::Null
        } else {
            json!(self.usd)
        };
        json["estimated"] = json!(self.estimated);
        json["unpriced"] = json!(self.unpriced);
        json
    }
}

impl From<&Record> for Sum {
    fn from(record: &Record) -> Sum {
        Sum {
            tokens: record.tokens,
            usd: record.usd.unwrap_or(0.0),
            priced: record.usd.is_some(),
            unpriced: record.usd.is_none(),
            estimated: record.usd.is_some() && record.estimated,
        }
    }
}

/// Agent, provider and model.
type Key = (String, String, String);

/// The file, and its totals.
#[derive(Debug)]
pub struct Ledger {
    file: Option<File>,
    zone: TimeZone,
    /// By the user's day.
    days: BTreeMap<Date, BTreeMap<Key, Sum>>,
    /// By chat, with the time of its last use.
    chats: HashMap<String, (i64, Sum)>,
}

impl Ledger {
    /// Opens the file at `path`, creating it, and counts what is in it. Days are `zone`'s.
    pub fn open(path: &Path, zone: TimeZone) -> io::Result<Ledger> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .mode(0o600)
            .open(path)?;
        file.set_permissions(Permissions::from_mode(0o600))?;
        let mut ledger = Ledger::unsaved(zone);
        let mut lines = BufReader::new(&file);
        let mut line = Vec::new();
        let mut ended = true;
        while lines.read_until(b'\n', &mut line)? > 0 {
            ended = line.ends_with(b"\n");
            // A line cut off when the computer lost power is passed over.
            if let Ok(record) = serde_json::from_slice::<Record>(&line) {
                ledger.count(&record);
            }
            line.clear();
        }
        if !ended {
            file.write_all(b"\n")?;
        }
        ledger.file = Some(file);
        Ok(ledger)
    }

    /// Totals that aren't written anywhere, for when the file can't be opened.
    pub fn unsaved(zone: TimeZone) -> Ledger {
        Ledger {
            file: None,
            zone,
            days: BTreeMap::new(),
            chats: HashMap::new(),
        }
    }

    fn day(&self, time: i64) -> Date {
        let time = jiff::Timestamp::from_second(time).unwrap_or_default();
        time.to_zoned_datetime(self.zone.clone()).date()
    }

    fn count(&mut self, record: &Record) {
        let sum = Sum::from(record);
        let key = (
            record.agent.clone(),
            record.provider.clone(),
            record.model.clone(),
        );
        let day = self.day(record.time);
        let models = self.days.entry(day).or_default();
        models.entry(key).or_default().add(&sum);
        if let Some(chat) = &record.chat {
            let (last, total) = self.chats.entry(chat.clone()).or_default();
            *last = record.time.max(*last);
            total.add(&sum);
        }
    }

    /// Adds a use. It counts also when it couldn't be written.
    pub fn add(&mut self, record: &Record) -> io::Result<()> {
        self.count(record);
        let Some(file) = &mut self.file else {
            return Ok(());
        };
        let mut line = serde_json::to_vec(record).map_err(io::Error::other)?;
        line.push(b'\n');
        // In one write: a reader never sees half a line.
        file.write_all(&line)
    }

    /// The totals as the bus has them (`bus/usage.rs`), for the day and month it is at `now`.
    pub fn json(&self, now: i64) -> Value {
        let today = self.day(now);
        let month = today.first_of_month();
        let mut chats: Vec<_> = self
            .chats
            .iter()
            .filter(|(_, (last, _))| now - last < CHAT_KEPT)
            .collect();
        chats.sort_by_key(|(chat, (last, _))| (std::cmp::Reverse(*last), *chat));
        let chats: Vec<Value> = chats
            .into_iter()
            .map(|(chat, (last, sum))| {
                let mut json = sum.json();
                json["chat"] = json!(chat);
                json["last"] = json!(last);
                json
            })
            .collect();
        json!({
            "currency": "USD",
            "day": today.to_string(),
            "since": self.days.keys().next().map(Date::to_string),
            "today": self.total(today..=today),
            "month": self.total(month..=today),
            "all": self.total(Date::MIN..=Date::MAX),
            "chats": chats,
        })
    }

    /// The total of `days`, with each model's, the dearest first.
    fn total(&self, days: std::ops::RangeInclusive<Date>) -> Value {
        let mut models: BTreeMap<&Key, Sum> = BTreeMap::new();
        for (key, sum) in self.days.range(days).flat_map(|(_, models)| models) {
            models.entry(key).or_default().add(sum);
        }
        let mut all = Sum::default();
        models.values().for_each(|sum| all.add(sum));
        let mut models: Vec<_> = models.into_iter().collect();
        models.sort_by(|(_, a), (_, b)| b.usd.total_cmp(&a.usd));
        let models: Vec<Value> = models
            .into_iter()
            .map(|((agent, provider, model), sum)| {
                let mut json = sum.json();
                json["agent"] = json!(agent);
                json["provider"] = json!(provider);
                json["model"] = json!(model);
                // Where an estimate's prices come from, and how old they are.
                if sum.estimated
                    && let Some((source, checked)) = skyarch_models::prices::source(provider)
                {
                    json["prices"] = json!({ "source": source, "checked": checked });
                }
                json
            })
            .collect();
        let mut json = all.json();
        json["models"] = json!(models);
        json
    }

    /// When the user's next day begins after `now`: today's total starts over.
    pub fn next_day(&self, now: i64) -> i64 {
        let next = self.day(now).tomorrow().and_then(|day| {
            let start = day.to_zoned_datetime(self.zone.clone())?;
            Ok(start.timestamp().as_second())
        });
        next.unwrap_or(now + 24 * 60 * 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-21, 12:00 UTC.
    const NOON: i64 = 1_797_854_400;
    const HOUR: i64 = 3600;
    const DAY: i64 = 24 * HOUR;

    fn used(model: &str, input: u64, cost: Option<f64>) -> Use {
        Use {
            model: model.into(),
            input,
            output: 10,
            cost,
            ..Use::default()
        }
    }

    fn close(value: &Value, wanted: f64) {
        let amount = value.as_f64().expect("an amount");
        assert!((amount - wanted).abs() < 1e-9, "{amount} isn't {wanted}");
    }

    #[test]
    fn totals_are_by_day_month_and_model() {
        let mut ledger = Ledger::unsaved(TimeZone::UTC);
        let mut add = |time: i64, provider: &str, used: Use, chat: Option<&str>| {
            let chat = chat.map(str::to_owned);
            let record = Record::new(time, "skyarch", provider, used, false, chat);
            ledger.add(&record).unwrap();
        };
        let router = |cost: f64| used("qwen/qwen3-vl", 100, Some(cost));
        add(NOON - 40 * DAY, "openrouter", router(4.0), None);
        add(NOON - 2 * DAY, "openrouter", router(2.0), Some("old"));
        add(NOON, "openrouter", router(1.0), Some("c1"));
        add(
            NOON,
            "anthropic",
            used("claude-opus-5-5", 1_000_000, None),
            Some("c1"),
        );
        let json = ledger.json(NOON + HOUR);
        assert_eq!(
            (&json["day"], &json["since"]),
            (&json!("2026-12-21"), &json!("2026-11-11"))
        );
        // 4 dollars for the input, 0.0002 for the output.
        close(&json["today"]["usd"], 5.0002);
        close(&json["month"]["usd"], 7.0002);
        close(&json["all"]["usd"], 11.0002);
        assert_eq!(json["today"]["estimated"], true);
        let models = json["today"]["models"].as_array().unwrap();
        assert_eq!(
            (&models[0]["model"], &models[0]["estimated"]),
            (&json!("claude-opus-5-5"), &json!(true))
        );
        assert!(models[0]["prices"]["checked"].is_string());
        assert_eq!(
            (&models[1]["provider"], &models[1]["estimated"]),
            (&json!("openrouter"), &json!(false))
        );
        // Only chats of the last day.
        let chats = json["chats"].as_array().unwrap();
        assert_eq!(chats.len(), 1);
        close(&chats[0]["usd"], 5.0002);
        assert_eq!(ledger.next_day(NOON), NOON + 12 * HOUR);
        // Tomorrow, today's is nothing, and nothing is $0.
        close(&ledger.json(NOON + DAY)["today"]["usd"], 0.0);
    }

    #[test]
    fn a_price_not_known_is_never_zero() {
        let mut ledger = Ledger::unsaved(TimeZone::UTC);
        let unknown = Record::new(NOON, "codex", "gateway", used("m", 7, None), true, None);
        assert_eq!(unknown.usd, None);
        ledger.add(&unknown).unwrap();
        let today = &ledger.json(NOON)["today"];
        assert_eq!(
            (&today["usd"], &today["unpriced"]),
            (&Value::Null, &json!(true))
        );
        assert_eq!(
            (&today["input"], &today["estimated"]),
            (&json!(7), &json!(false))
        );
        // The rest of a turn that was stopped: a listed price times nothing isn't $0 either.
        let rest = Use {
            model: "claude-opus-5-5".into(),
            ..Use::default()
        };
        let rest = Record::new(NOON, "claude-code", "anthropic", rest, true, None);
        assert_eq!(rest.usd, None);
        // Beside one that is known, the total says it is not all.
        let known = Record::new(
            NOON,
            "codex",
            "gateway",
            used("n", 7, Some(0.5)),
            true,
            None,
        );
        ledger.add(&known).unwrap();
        let today = &ledger.json(NOON)["today"];
        close(&today["usd"], 0.5);
        assert_eq!(
            (&today["unpriced"], &today["estimated"]),
            (&json!(true), &json!(true))
        );
    }

    #[test]
    fn the_file_is_private_and_counted_again() {
        let dir = std::env::temp_dir().join(format!("skyarchd-spend-{}", std::process::id()));
        let path = dir.join("spend.jsonl");
        let _ = fs::remove_dir_all(&dir);
        let record = |cost: f64| {
            let used = used("m", 5, Some(cost));
            Record::new(NOON, "skyarch", "openrouter", used, false, Some("c".into()))
        };
        let mut ledger = Ledger::open(&path, TimeZone::UTC).unwrap();
        ledger.add(&record(0.25)).unwrap();
        // The power went in the middle of a line.
        let mut torn = OpenOptions::new().append(true).open(&path).unwrap();
        torn.write_all(b"{\"time\":17").unwrap();
        let mut again = Ledger::open(&path, TimeZone::UTC).unwrap();
        again.add(&record(0.5)).unwrap();
        let last = Ledger::open(&path, TimeZone::UTC).unwrap();
        close(&last.json(NOON)["all"]["usd"], 0.75);
        assert_eq!(last.json(NOON), again.json(NOON));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
