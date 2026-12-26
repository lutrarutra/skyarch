//! What the agents' plans still allow and what paid requests cost, as the settings and the shell show it: read from
//! the daemon's `ai.skyarch.AgentUsage1` (skyarchd's `bus/usage.rs` says what is in it) and put in
//! words here, apart from the widgets that draw it (`widget`).
//!
//! Plans differ, so the limits are whatever list the daemon gives: each is drawn by its own label
//! and figures, and nothing here knows a provider or a kind of window. What isn't known is said to
//! be unknown, never 0. Percentages are of what is used. Amounts computed from list prices say
//! "about", and totals that leave something out say so.
//!
//! Shown in three places: an agent's row in the settings ([`account_view`],
//! [`spend_view`]), a line in a chat's picker ([`picker_line`]), and a line in a chat when a limit
//! gets near or is reached ([`Warned`]).

pub mod widget;

use std::collections::HashMap;

use gtk::glib;
use serde_json::Value;

/// A figure read longer ago than this is shown as old.
const OLD: i64 = 60 * 60;
const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// What the daemon says about the agents' usage.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Usage {
    pub accounts: Vec<Account>,
    pub spend: Spend,
}

/// Who pays for what an agent uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Billing {
    Subscription,
    PayPerUse,
    SignedOut,
    #[default]
    Unknown,
}

/// An agent's account.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Account {
    /// The agent's ID, and its name.
    pub agent: String,
    pub name: String,
    pub billing: Billing,
    pub read_at: Option<i64>,
    /// A reading is being made.
    pub reading: bool,
    /// Why the last one failed.
    pub error: Option<String>,
    /// The limit closest to running out.
    pub tightest: Option<String>,
    pub limits: Vec<Limit>,
}

/// How a limit stands; of two, the greater is the more pressing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    #[default]
    Unknown,
    Ok,
    Near,
    Reached,
}

/// A limit of a plan. Only its ID and label are certain.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Limit {
    pub id: String,
    pub label: String,
    pub window_minutes: Option<i64>,
    pub used_percent: Option<f64>,
    pub used: Option<f64>,
    pub max: Option<f64>,
    pub left: Option<f64>,
    pub unit: Option<String>,
    pub unlimited: bool,
    pub beyond_plan: bool,
    pub resets_at: Option<i64>,
    pub has_reset: bool,
    pub state: State,
    pub read_at: Option<i64>,
}

/// What paid requests cost.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spend {
    /// The first day recorded, `2026-11-11`.
    pub since: Option<String>,
    pub today: Vec<ModelSpend>,
    pub month: Vec<ModelSpend>,
    pub all: Vec<ModelSpend>,
    /// Each chat of the last day.
    pub chats: Vec<(String, Cost)>,
}

/// What an agent's requests to a model cost.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelSpend {
    pub agent: String,
    pub provider: String,
    pub model: String,
    pub cost: Cost,
    /// The day the list prices of an estimate were read.
    pub prices_of: Option<String>,
}

/// What some requests cost.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cost {
    /// None: no request has a known price, or there was none.
    pub usd: Option<f64>,
    /// Some of it is computed from list prices.
    pub estimated: bool,
    /// Some requests have no known price, and aren't in it.
    pub unpriced: bool,
    /// Tokens sent (the prompt, cached or not) and written.
    pub sent: u64,
    pub written: u64,
}

impl Usage {
    /// From the daemon's `Limits` and `Spend`; what can't be read is left out.
    pub fn parse(limits: &str, spend: &str) -> Usage {
        let limits: Value = serde_json::from_str(limits).unwrap_or_default();
        let spend: Value = serde_json::from_str(spend).unwrap_or_default();
        Usage {
            accounts: items(&limits).filter_map(Account::parse).collect(),
            spend: Spend {
                since: text(&spend["since"]),
                today: models(&spend["today"]),
                month: models(&spend["month"]),
                all: models(&spend["all"]),
                chats: items(&spend["chats"])
                    .filter_map(|chat| Some((text(&chat["chat"])?, Cost::parse(chat))))
                    .collect(),
            },
        }
    }

    pub fn account(&self, agent: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.agent == agent)
    }
}

fn items(list: &Value) -> impl Iterator<Item = &Value> {
    list.as_array().into_iter().flatten()
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn models(total: &Value) -> Vec<ModelSpend> {
    items(&total["models"])
        .filter_map(|model| {
            Some(ModelSpend {
                agent: text(&model["agent"])?,
                provider: text(&model["provider"])?,
                model: text(&model["model"])?,
                cost: Cost::parse(model),
                prices_of: text(&model["prices"]["checked"]),
            })
        })
        .collect()
}

impl Account {
    fn parse(value: &Value) -> Option<Account> {
        Some(Account {
            agent: text(&value["agent"])?,
            name: text(&value["name"])?,
            billing: match value["billing"].as_str() {
                Some("subscription") => Billing::Subscription,
                Some("pay-per-use") => Billing::PayPerUse,
                Some("signed-out") => Billing::SignedOut,
                _ => Billing::Unknown,
            },
            read_at: value["read_at"].as_i64(),
            reading: value["reading"] == true,
            error: text(&value["error"]),
            tightest: text(&value["tightest"]),
            limits: items(&value["limits"]).filter_map(Limit::parse).collect(),
        })
    }
}

impl Limit {
    fn parse(value: &Value) -> Option<Limit> {
        let id = text(&value["id"])?;
        Some(Limit {
            label: text(&value["label"]).unwrap_or_else(|| id.clone()),
            id,
            window_minutes: value["window_minutes"].as_i64(),
            used_percent: value["used_percent"].as_f64(),
            used: value["used"].as_f64(),
            max: value["max"].as_f64(),
            left: value["left"].as_f64(),
            unit: text(&value["unit"]),
            unlimited: value["unlimited"] == true,
            beyond_plan: value["beyond_plan"] == true,
            resets_at: value["resets_at"].as_i64(),
            has_reset: value["has_reset"] == true,
            state: match value["state"].as_str() {
                Some("ok") => State::Ok,
                Some("near") => State::Near,
                Some("reached") => State::Reached,
                _ => State::Unknown,
            },
            read_at: value["read_at"].as_i64(),
        })
    }
}

impl Cost {
    fn parse(value: &Value) -> Cost {
        let count = |field: &str| value[field].as_u64().unwrap_or(0);
        Cost {
            usd: value["usd"].as_f64(),
            estimated: value["estimated"] == true,
            unpriced: value["unpriced"] == true,
            sent: ["input", "cache_read", "cache_write", "cache_write_long"]
                .into_iter()
                .map(count)
                .sum(),
            written: count("output"),
        }
    }

    /// Several added up; None when there are none.
    fn sum<'a>(costs: impl Iterator<Item = &'a Cost>) -> Option<Cost> {
        costs.copied().reduce(|a, b| Cost {
            usd: match (a.usd, b.usd) {
                (None, None) => None,
                (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
            },
            estimated: a.estimated || b.estimated,
            unpriced: a.unpriced || b.unpriced,
            sent: a.sent + b.sent,
            written: a.written + b.written,
        })
    }

    /// `about $4.20`: with what makes it less than exact.
    fn words(&self) -> String {
        let Some(usd) = self.usd else {
            return "price unknown".into();
        };
        let about = if self.estimated { "about " } else { "" };
        let more = if self.unpriced {
            ", and more at an unknown price"
        } else {
            ""
        };
        // Less than a cent isn't nothing.
        if usd > 0.0 && usd < 0.01 {
            format!("{about}${usd:.4}{more}")
        } else {
            format!("{about}${usd:.2}{more}")
        }
    }
}

/// A line about one thing: a limit, or an amount spent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    pub label: String,
    /// The figure: `26% used`, `$12.50 of $50.00 spent`.
    pub value: String,
    /// How full its bar is, 0 to 1; None: there is no telling.
    pub bar: Option<f64>,
    /// More, quieter: `Resets in 2 h 10 min`.
    pub detail: String,
    pub state: State,
    /// Read long ago.
    pub old: bool,
}

/// An agent's limits, as its tab shows them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccountView {
    /// `Read 3 min ago`.
    pub read: String,
    pub reading: bool,
    /// What there is to say in place of limits.
    pub note: Option<String>,
    /// Why the last reading failed.
    pub problem: Option<String>,
    /// The plan's own limits.
    pub plan: Vec<Row>,
    /// What is used, and may be paid for, beyond them.
    pub beyond: Vec<Row>,
}

/// What an agent's paid requests cost, as its tab shows them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpendView {
    pub totals: Vec<Row>,
    /// This month's, by model; every month's when this one has none.
    pub models: Vec<Row>,
    pub models_of: &'static str,
    pub notes: Vec<String>,
}

/// An agent's limits, to show in its tab; None when there is nothing to say: no such agent, or
/// nobody signed in (`signed_in`, as the agent itself last said), which the tab says already.
pub fn account_view(account: &Account, signed_in: Option<bool>, now: i64) -> Option<AccountView> {
    if signed_in == Some(false) {
        return None;
    }
    let rows = |beyond: bool| -> Vec<Row> {
        let limits = account.limits.iter();
        limits
            .filter(|limit| limit.beyond_plan == beyond)
            .map(|limit| row(limit, now))
            .collect()
    };
    let note = match account.billing {
        _ if !account.limits.is_empty() => None,
        Billing::PayPerUse => Some("Paid by use, so there are no limits: only what it costs."),
        Billing::Subscription => Some("Its plan reports no limits."),
        // Signed in since it was read, or never read.
        Billing::SignedOut | Billing::Unknown => Some("Not read yet."),
    };
    let known = matches!(account.billing, Billing::Subscription | Billing::PayPerUse);
    Some(AccountView {
        read: account
            .read_at
            .filter(|_| known)
            .map_or_else(String::new, |at| format!("Read {}", ago(now - at))),
        reading: account.reading,
        note: note.map(str::to_owned),
        problem: account
            .error
            .as_ref()
            .map(|e| format!("The last reading failed: {e}")),
        plan: rows(false),
        beyond: rows(true),
    })
}

/// A limit in words.
fn row(limit: &Limit, now: i64) -> Row {
    let used = used_words(limit);
    let mut details: Vec<String> = Vec::new();
    let value = if limit.unlimited {
        details.extend(used);
        "Unlimited".to_owned()
    } else if limit.state == State::Reached && !limit.is_money() {
        // Amounts say more than the share, which is all of it.
        details.extend(amounts(limit));
        "Used up".to_owned()
    } else {
        match (limit.state, used) {
            (State::Reached, used) => {
                details.push("used up".into());
                used.unwrap_or_else(|| "Used up".into())
            }
            (state, Some(used)) => {
                if state == State::Near {
                    details.push("nearly used up".into());
                }
                // The amounts, when the share came first.
                details.extend(amounts(limit).filter(|a| *a != used));
                used
            }
            (State::Near, None) => "Nearly used up".to_owned(),
            (_, None) if limit.has_reset => {
                details.push("has reset since it was read".into());
                "Not known".to_owned()
            }
            (_, None) => {
                details.push("how much is used isn't reported".into());
                "Not known".to_owned()
            }
        }
    };
    if let Some(resets) = limit.resets_at.filter(|&at| at > now) {
        details.push(format!("resets in {}", duration(resets - now)));
    }
    let read = limit.read_at.map(|at| now - at);
    let old = read.is_some_and(|age| age > OLD);
    if let Some(age) = read.filter(|_| old) {
        details.push(format!("read {}", ago(age)));
    }
    Row {
        label: limit.label.clone(),
        value,
        bar: limit.share(),
        detail: sentence(&details.join(" · ")),
        state: limit.state,
        old,
    }
}

impl Limit {
    /// Whether its amounts are money.
    fn is_money(&self) -> bool {
        let currency = |unit: &str| unit.len() == 3 && unit.bytes().all(|b| b.is_ascii_uppercase());
        self.unit.as_deref().is_some_and(currency) && (self.used.is_some() || self.left.is_some())
    }

    /// The share used, 0 to 1, if that can be told.
    fn share(&self) -> Option<f64> {
        if self.unlimited {
            return None;
        }
        let share = match (self.used_percent, self.used, self.max) {
            (Some(percent), _, _) => percent / 100.0,
            (None, Some(used), Some(max)) if max > 0.0 => used / max,
            _ if self.state == State::Reached => 1.0,
            _ => return None,
        };
        Some(share.clamp(0.0, 1.0))
    }
}

/// How much of a limit is used: money as amounts, anything else as the share if it is told.
fn used_words(limit: &Limit) -> Option<String> {
    let share = limit.used_percent.map(percent);
    if limit.is_money() {
        amounts(limit).or(share)
    } else {
        share.or_else(|| amounts(limit))
    }
}

/// A limit's amounts: `$12.50 of $50.00 spent`, `40 of 100 requests used`, `300 credits left`.
fn amounts(limit: &Limit) -> Option<String> {
    let unit = limit.unit.as_deref();
    let done = if limit.is_money() { "spent" } else { "used" };
    match (limit.used, limit.max, limit.left) {
        (Some(used), Some(max), _) if limit.is_money() => Some(format!(
            "{} of {} {done}",
            amount(used, unit),
            amount(max, unit)
        )),
        (Some(used), Some(max), _) => {
            Some(format!("{} of {} {done}", number(used), amount(max, unit)))
        }
        (Some(used), None, _) => Some(format!("{} {done}", amount(used, unit))),
        (None, _, Some(left)) => Some(format!("{} left", amount(left, unit))),
        (None, _, None) => None,
    }
}

/// `$12.50`, `12.50 EUR`, `300 credits`.
fn amount(value: f64, unit: Option<&str>) -> String {
    match unit {
        Some("USD") => format!("${value:.2}"),
        Some(unit) if unit.len() == 3 && unit.bytes().all(|b| b.is_ascii_uppercase()) => {
            format!("{value:.2} {unit}")
        }
        Some(unit) => format!("{} {unit}", number(value)),
        None => number(value),
    }
}

/// A number without needless decimals.
fn number(value: f64) -> String {
    if value.fract().abs() < 0.005 {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    }
}

/// `26% used`. Not all until it is, and not nothing when it is something.
fn percent(percent: f64) -> String {
    if percent > 0.0 && percent < 1.0 {
        return "under 1% used".into();
    }
    let whole = percent.round();
    let shown = if percent < 100.0 {
        whole.min(99.0)
    } else {
        whole
    };
    format!("{shown:.0}% used")
}

/// A length of time in its two largest units: `2 h 10 min`, `3 d 4 h`.
fn duration(seconds: i64) -> String {
    let minutes = seconds.max(0) / MINUTE;
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, 0) => "under a minute".into(),
        (0, 0, m) => format!("{m} min"),
        (0, h, 0) => format!("{h} h"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, 0, _) => format!("{d} d"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

/// How long ago, by its largest unit.
fn ago(seconds: i64) -> String {
    match seconds {
        i64::MIN..MINUTE => "just now".into(),
        MINUTE..HOUR => format!("{} min ago", seconds / MINUTE),
        HOUR..DAY => format!("{} h ago", seconds / HOUR),
        _ => format!("{} d ago", seconds / DAY),
    }
}

fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// What the paid requests of `agent` cost, to show in its tab; None when it has made none.
pub fn spend_view(spend: &Spend, agent: &str) -> Option<SpendView> {
    let own = |models: &[ModelSpend]| -> Vec<ModelSpend> {
        models
            .iter()
            .filter(|m| m.agent == agent)
            .cloned()
            .collect()
    };
    let (today, month, all) = (own(&spend.today), own(&spend.month), own(&spend.all));
    let total = Cost::sum(all.iter().map(|m| &m.cost))?;
    let since = spend.since.as_deref().unwrap_or("the start");
    let totals = [
        ("Today".to_owned(), &today),
        ("This month".to_owned(), &month),
        (format!("Since {since}"), &all),
    ];
    let mut notes = Vec::new();
    if total.estimated {
        let read = all.iter().filter_map(|m| m.prices_of.as_deref()).min();
        notes.push(match read {
            Some(day) => format!(
                "“About”: computed from the providers' list prices, read on {day}. The bill may \
                 differ."
            ),
            None => "“About”: computed from list prices. The bill may differ.".to_owned(),
        });
    }
    if total.unpriced {
        notes.push("Requests at an unknown price aren't in the totals.".to_owned());
    }
    let (models, models_of) = if month.is_empty() {
        (all.clone(), "By model")
    } else {
        (month.clone(), "By model, this month")
    };
    Some(SpendView {
        totals: totals
            .into_iter()
            .map(|(label, models)| Row {
                label,
                value: Cost::sum(models.iter().map(|m| &m.cost))
                    .map_or_else(|| "Nothing".to_owned(), |cost| sentence(&cost.words())),
                ..Row::default()
            })
            .collect(),
        models: models
            .iter()
            .map(|m| Row {
                label: m.model.clone(),
                value: sentence(&m.cost.words()),
                detail: format!(
                    "{} · {} tokens sent, {} written",
                    m.provider,
                    count(m.cost.sent),
                    count(m.cost.written)
                ),
                ..Row::default()
            })
            .collect(),
        models_of,
        notes,
    })
}

/// A count as people say it: 950, 12k, 1.2M.
fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{}k", n / 1_000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// Who pays for the model a chat uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payer {
    /// Nobody: the model runs on this computer.
    Nobody,
    /// The agent's own account: its plan, or by use.
    Account,
    /// Another provider the agent asks, by use.
    ByUse,
}

/// The line about usage in a chat's picker: the tightest limit of the plan it draws on, or what it
/// has spent. None when there is nothing worth knowing.
pub fn picker_line(
    usage: &Usage,
    agent: &str,
    payer: Payer,
    chat: Option<&str>,
    now: i64,
) -> Option<Row> {
    let by_use = match payer {
        Payer::Nobody => return None,
        Payer::ByUse => true,
        Payer::Account => {
            let account = usage.account(agent)?;
            match account.billing {
                Billing::Subscription => {
                    let tightest = account.tightest.as_ref()?;
                    let limit = account.limits.iter().find(|l| l.id == *tightest)?;
                    return Some(row(limit, now));
                }
                Billing::PayPerUse => true,
                Billing::SignedOut | Billing::Unknown => false,
            }
        }
    };
    if !by_use {
        return None;
    }
    let spend = &usage.spend;
    let here = chat.and_then(|id| spend.chats.iter().find(|(chat, _)| chat == id));
    let today = Cost::sum(
        spend
            .today
            .iter()
            .filter(|m| m.agent == agent)
            .map(|m| &m.cost),
    );
    let line = |label: &str, cost: &Cost, detail| Row {
        label: label.into(),
        value: sentence(&cost.words()),
        detail,
        ..Row::default()
    };
    match (here, today) {
        (Some((_, cost)), today) => {
            let today = today.map_or_else(String::new, |t| format!("Today: {}", t.words()));
            Some(line("Spent in this chat", cost, today))
        }
        (None, Some(today)) => Some(line("Spent today", &today, String::new())),
        (None, None) => None,
    }
}

/// Whether to have an agent's limits read again while its tab is seen: `since` its last asking, in
/// seconds. Sooner when it is signed in and the last reading found nobody.
pub fn read_again(account: Option<&Account>, signed_in: Option<bool>, since: Option<u64>) -> bool {
    const EVERY: u64 = 3 * 60;
    let Some(since) = since else {
        return signed_in != Some(false);
    };
    let unread = account
        .is_some_and(|a| !a.reading && matches!(a.billing, Billing::SignedOut | Billing::Unknown));
    match signed_in {
        Some(false) => false,
        Some(true) if unread => since >= 30,
        _ => since >= EVERY,
    }
}

/// A limit that got near or was reached, to say in a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub text: String,
    pub reached: bool,
}

/// What was said of a limit, and when it resets as known then.
#[derive(Debug)]
struct Said {
    state: State,
    resets_at: Option<i64>,
}

/// The limits the chats were told about: each once when it gets near and once when it is reached,
/// until it resets.
#[derive(Debug, Default)]
pub struct Warned(HashMap<(String, String), Said>);

impl Warned {
    /// What to say now about the limits of `account`'s plan. `moment` puts a time in words.
    pub fn take(
        &mut self,
        account: &Account,
        now: i64,
        moment: impl Fn(i64) -> String,
    ) -> Vec<Warning> {
        if account.billing != Billing::Subscription {
            return Vec::new();
        }
        let mut warnings = Vec::new();
        for limit in &account.limits {
            let key = (account.agent.clone(), limit.id.clone());
            if limit.state < State::Near {
                // One without a reset time (a balance) is said again if it runs low again.
                if self.0.get(&key).is_some_and(|s| s.resets_at.is_none()) {
                    self.0.remove(&key);
                }
                continue;
            }
            let said = self.0.get(&key).filter(|said| said.holds(limit, now));
            if said.is_some_and(|said| said.state >= limit.state) {
                continue;
            }
            let resets_at = limit.resets_at.filter(|&at| at > now);
            self.0.insert(
                key,
                Said {
                    state: limit.state,
                    resets_at,
                },
            );
            let reached = limit.state == State::Reached;
            let mut text = format!("{}'s limit “{}” is ", account.name, limit.label);
            text += match (reached, used_words(limit)) {
                (true, _) => "used up.".to_owned(),
                (false, Some(used)) => format!("nearly used up: {used}."),
                (false, None) => "nearly used up.".to_owned(),
            }
            .as_str();
            if let Some(at) = resets_at {
                text += &format!(" It resets {}.", moment(at));
            }
            warnings.push(Warning { text, reached });
        }
        warnings
    }
}

impl Said {
    /// Whether what was said is about the period `limit` is in now. A provider's reset time may
    /// move a little between readings; one much later is another period.
    fn holds(&self, limit: &Limit, now: i64) -> bool {
        match (self.resets_at, limit.resets_at) {
            (Some(said), _) if said <= now => false,
            (Some(said), Some(resets)) => {
                let slack = limit.window_minutes.map_or(HOUR, |m| m * MINUTE / 2);
                resets <= said + slack
            }
            _ => true,
        }
    }
}

/// Seconds since 1970, now.
pub fn now() -> i64 {
    glib::DateTime::now_utc().map_or(0, |now| now.to_unix())
}

/// A time to come as people say it, on this computer's clock: `at 18:30`, `on Monday at 09:00`,
/// `on 3 January`.
pub fn moment(at: i64) -> String {
    moment_in(at, now(), &glib::TimeZone::local())
}

fn moment_in(at: i64, now: i64, zone: &glib::TimeZone) -> String {
    let local = |time: i64| glib::DateTime::from_unix_utc(time).and_then(|t| t.to_timezone(zone));
    let (Ok(at_local), Ok(now_local)) = (local(at), local(now)) else {
        return format!("in {}", duration(at - now));
    };
    let format = if at_local.ymd() == now_local.ymd() {
        "at %H:%M"
    } else if at - now < 6 * DAY {
        "on %A at %H:%M"
    } else {
        "on %-d %B"
    };
    at_local
        .format(format)
        .map_or_else(|_| format!("in {}", duration(at - now)), |t| t.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_797_854_400;

    fn account(limits: Value) -> Account {
        let tightest = limits[0]["id"].clone();
        Account::parse(&json!({
            "agent": "claude-code", "name": "Claude Code", "billing": "subscription",
            "read_at": NOW - 200, "tightest": tightest, "limits": limits,
        }))
        .unwrap()
    }

    fn one(limit: Value) -> Row {
        row(&Limit::parse(&limit).unwrap(), NOW)
    }

    fn spend(models: Value) -> Spend {
        let spend = json!({
            "since": "2026-11-11",
            "today": { "models": models }, "month": { "models": models },
            "all": { "models": models },
            "chats": [{ "chat": "7-1", "usd": 0.42, "estimated": true, "unpriced": false }],
        });
        Usage::parse("", &spend.to_string()).spend
    }

    #[test]
    fn a_limit_says_what_is_used() {
        let shown = one(json!({ "id": "a", "label": "5 hours", "used_percent": 26.4,
            "resets_at": NOW + 7800, "state": "ok", "read_at": NOW }));
        assert_eq!(
            (shown.label.as_str(), shown.value.as_str()),
            ("5 hours", "26% used")
        );
        assert_eq!(shown.detail, "Resets in 2 h 10 min");
        assert!((shown.bar.unwrap() - 0.264).abs() < 1e-9 && !shown.old);
        let near = one(json!({ "id": "a", "used_percent": 99.7, "state": "near" }));
        assert_eq!(
            (near.value.as_str(), near.detail.as_str()),
            ("99% used", "Nearly used up")
        );
        let reached = one(json!({ "id": "a", "used_percent": 100, "state": "reached",
            "resets_at": NOW + 30 }));
        assert_eq!(
            (reached.value.as_str(), reached.bar),
            ("Used up", Some(1.0))
        );
        assert_eq!(reached.detail, "Resets in under a minute");
        assert_eq!(percent(0.0), "0% used");
        assert_eq!(percent(0.3), "under 1% used");
        assert_eq!(percent(104.0), "104% used");
    }

    #[test]
    fn what_isnt_known_is_never_nothing_used() {
        let reset = one(json!({ "id": "a", "state": "unknown", "has_reset": true }));
        assert_eq!((reset.value.as_str(), reset.bar), ("Not known", None));
        assert_eq!(reset.detail, "Has reset since it was read");
        let silent = one(json!({ "id": "new_kind" }));
        assert_eq!((silent.label.as_str(), silent.bar), ("new_kind", None));
        assert_eq!(silent.detail, "How much is used isn't reported");
    }

    #[test]
    fn an_old_reading_says_its_age() {
        let old = one(json!({ "id": "a", "used_percent": 5, "state": "ok",
            "resets_at": NOW + 3 * DAY + 4 * HOUR, "read_at": NOW - 5 * HOUR }));
        assert!(old.old);
        assert_eq!(old.detail, "Resets in 3 d 4 h · read 5 h ago");
    }

    #[test]
    fn money_shows_as_money_and_other_amounts_in_their_unit() {
        let extra = one(
            json!({ "id": "x", "used_percent": 25, "used": 12.5, "max": 50,
            "unit": "USD", "state": "ok", "beyond_plan": true }),
        );
        assert_eq!(extra.value, "$12.50 of $50.00 spent");
        assert_eq!(extra.bar, Some(0.25));
        let reached = one(json!({ "id": "x", "used": 50, "max": 50, "unit": "USD",
            "state": "reached" }));
        assert_eq!(reached.value, "$50.00 of $50.00 spent");
        assert_eq!(
            (reached.detail.as_str(), reached.bar),
            ("Used up", Some(1.0))
        );
        let euros = one(json!({ "id": "x", "left": 3, "unit": "EUR", "state": "ok" }));
        assert_eq!((euros.value.as_str(), euros.bar), ("3.00 EUR left", None));
        let credits = one(json!({ "id": "x", "left": 12.5, "unit": "credits", "state": "ok" }));
        assert_eq!(credits.value, "12.50 credits left");
        let requests = one(json!({ "id": "x", "used": 40, "max": 100, "unit": "requests" }));
        assert_eq!(
            (requests.value.as_str(), requests.bar),
            ("40 of 100 requests used", Some(0.4))
        );
        let unlimited = one(json!({ "id": "x", "unlimited": true, "used": 4, "unit": "USD" }));
        assert_eq!(
            (unlimited.value.as_str(), unlimited.bar),
            ("Unlimited", None)
        );
        assert_eq!(unlimited.detail, "$4.00 spent");
    }

    #[test]
    fn a_tab_has_the_plans_limits_apart_from_what_is_beyond() {
        let known = account(json!([
            { "id": "a", "label": "Weekly", "used_percent": 10, "state": "ok" },
            { "id": "x", "label": "Extra usage", "used": 1, "unit": "USD", "beyond_plan": true },
        ]));
        let view = account_view(&known, Some(true), NOW).unwrap();
        assert_eq!((view.plan.len(), view.beyond.len()), (1, 1));
        assert_eq!((view.read.as_str(), &view.note), ("Read 3 min ago", &None));
        // Signed out: the tab says so already, and the limits were another account's.
        assert_eq!(account_view(&known, Some(false), NOW), None);
    }

    #[test]
    fn a_tab_without_limits_says_why() {
        let note = |billing: &str, error: Value| {
            let account = Account::parse(&json!({ "agent": "codex", "name": "Codex",
                "billing": billing, "read_at": NOW, "error": error, "limits": [] }))
            .unwrap();
            account_view(&account, Some(true), NOW).unwrap()
        };
        assert_eq!(note("unknown", Value::Null).note.unwrap(), "Not read yet.");
        assert_eq!(
            note("signed-out", Value::Null).note.unwrap(),
            "Not read yet."
        );
        assert_eq!(note("signed-out", Value::Null).read, "");
        assert!(
            note("pay-per-use", Value::Null)
                .note
                .unwrap()
                .contains("Paid by use")
        );
        assert!(
            note("subscription", Value::Null)
                .note
                .unwrap()
                .contains("no limits")
        );
        let failed = note("unknown", json!("it didn't answer"));
        assert!(failed.problem.unwrap().ends_with("it didn't answer"));
    }

    #[test]
    fn spend_says_about_and_what_it_leaves_out() {
        let models = json!([
            { "agent": "skyarch", "provider": "anthropic", "model": "claude-opus-5-5",
              "usd": 4.0, "estimated": true, "input": 1_000_000, "cache_read": 200_000,
              "output": 12_000, "prices": { "checked": "2026-12-21" } },
            { "agent": "skyarch", "provider": "openrouter", "model": "new", "usd": null,
              "unpriced": true },
            { "agent": "codex", "provider": "openai", "model": "gpt", "usd": 9.0 },
        ]);
        let view = spend_view(&spend(models.clone()), "skyarch").unwrap();
        assert_eq!(
            view.totals[0].value,
            "About $4.00, and more at an unknown price"
        );
        assert_eq!(view.totals[2].label, "Since 2026-11-11");
        assert_eq!(view.models[0].value, "About $4.00");
        assert_eq!(
            view.models[0].detail,
            "anthropic · 1.2M tokens sent, 12k written"
        );
        assert_eq!(view.models[1].value, "Price unknown");
        assert!(view.notes[0].contains("2026-12-21") && view.notes[1].contains("aren't in"));
        let exact = spend_view(&spend(models), "codex").unwrap();
        assert_eq!(
            (exact.totals[0].value.as_str(), exact.notes.len()),
            ("$9.00", 0)
        );
        assert_eq!(spend_view(&spend(json!([])), "skyarch"), None);
        let small = Cost {
            usd: Some(0.0012),
            ..Cost::default()
        };
        assert_eq!(small.words(), "$0.0012");
    }

    #[test]
    fn the_picker_shows_only_what_is_worth_knowing() {
        let mut usage = Usage {
            accounts: vec![account(json!([
                { "id": "a", "label": "Weekly", "used_percent": 70, "state": "ok" },
                { "id": "b", "label": "5 hours", "used_percent": 1, "state": "ok" },
            ]))],
            spend: spend(
                json!([{ "agent": "claude-code", "provider": "anthropic", "model": "m",
                "usd": 1.3, "estimated": true }]),
            ),
        };
        let line = |usage: &Usage, payer, chat| picker_line(usage, "claude-code", payer, chat, NOW);
        let shown = line(&usage, Payer::Account, None).unwrap();
        assert_eq!(
            (shown.label.as_str(), shown.value.as_str()),
            ("Weekly", "70% used")
        );
        assert_eq!(line(&usage, Payer::Nobody, Some("7-1")), None);
        let paid = line(&usage, Payer::ByUse, Some("7-1")).unwrap();
        assert_eq!(
            [&paid.label, &paid.value, &paid.detail],
            ["Spent in this chat", "About $0.42", "Today: about $1.30"]
        );
        let paid = line(&usage, Payer::ByUse, None).unwrap();
        assert_eq!(
            [&paid.label, &paid.value, &paid.detail],
            ["Spent today", "About $1.30", ""]
        );
        // Read, but nothing says how it stands; or not read; or nothing spent.
        usage.accounts[0].tightest = None;
        assert_eq!(line(&usage, Payer::Account, None), None);
        usage.accounts[0].billing = Billing::Unknown;
        assert_eq!(line(&usage, Payer::Account, Some("7-1")), None);
        usage.accounts[0].billing = Billing::PayPerUse;
        assert!(line(&usage, Payer::Account, None).is_some());
        usage.spend = Spend::default();
        assert_eq!(line(&usage, Payer::Account, Some("7-1")), None);
    }

    #[test]
    fn a_seen_tab_has_its_limits_read_every_few_minutes() {
        let read = account(json!([]));
        assert!(read_again(Some(&read), Some(true), None));
        assert!(!read_again(Some(&read), Some(true), Some(60)));
        assert!(read_again(Some(&read), Some(true), Some(180)));
        assert!(!read_again(Some(&read), Some(false), None));
        // Just signed in: the reading from before found nobody.
        let nobody = Account {
            billing: Billing::SignedOut,
            ..read
        };
        assert!(read_again(Some(&nobody), Some(true), Some(60)));
        assert!(!read_again(Some(&nobody), Some(true), Some(10)));
    }

    #[test]
    fn a_chat_is_told_once_for_each_period() {
        let mut warned = Warned::default();
        let mut take = |percent: f64, state: &str, resets: i64, now: i64| {
            let account = account(
                json!([{ "id": "a", "label": "5 hours", "window_minutes": 300,
                "used_percent": percent, "state": state, "resets_at": resets }]),
            );
            warned.take(&account, now, |_| "at 18:30".into())
        };
        let resets = NOW + 2 * HOUR;
        assert!(take(50.0, "ok", resets, NOW).is_empty());
        let near = take(85.0, "near", resets, NOW);
        assert_eq!(
            near[0].text,
            "Claude Code's limit “5 hours” is nearly used up: 85% used. It resets at 18:30."
        );
        assert!(!near[0].reached);
        // The next turns, even as the reset time moves a little.
        assert!(take(88.0, "near", resets + 40, NOW + 60).is_empty());
        let reached = take(100.0, "reached", resets, NOW + 120);
        assert!(reached[0].reached && reached[0].text.contains("is used up. It resets"));
        assert!(take(100.0, "reached", resets, NOW + 180).is_empty());
        assert!(take(99.0, "near", resets, NOW + 240).is_empty());
        // The next period, and one that began early.
        let next = resets + 5 * HOUR;
        assert_eq!(take(81.0, "near", next, resets + 60).len(), 1);
        assert_eq!(take(81.0, "near", next + 4 * HOUR, resets + 120).len(), 1);
    }

    #[test]
    fn a_balance_is_told_again_when_it_runs_low_again() {
        let mut warned = Warned::default();
        let mut take = |state: &str| {
            let account = account(json!([{ "id": "c", "label": "Credits", "left": 2,
                "unit": "credits", "state": state }]));
            warned.take(&account, NOW, |_| String::new())
        };
        assert_eq!(
            take("near")[0].text,
            "Claude Code's limit “Credits” is nearly used up: 2 credits left."
        );
        assert!(take("near").is_empty());
        assert!(take("ok").is_empty());
        assert_eq!(take("near").len(), 1);
    }

    #[test]
    fn a_time_to_come_reads_as_people_say_it() {
        // NOW is Monday 2026-12-21, 12:00 UTC.
        let zone = glib::TimeZone::utc();
        assert_eq!(moment_in(NOW + 6 * HOUR + 1800, NOW, &zone), "at 18:30");
        assert!(moment_in(NOW + 21 * HOUR, NOW, &zone).ends_with(" at 09:00"));
        assert!(moment_in(NOW + 13 * DAY, NOW, &zone).starts_with("on 3 "));
    }

    #[test]
    fn what_the_daemon_says_is_read_whole_or_not_at_all() {
        assert_eq!(Usage::parse("", "{"), Usage::default());
        let usage = Usage::parse(
            r#"[{"agent":"codex","name":"Codex","billing":"new"},{}]"#,
            "{}",
        );
        assert_eq!(usage.accounts.len(), 1);
        assert_eq!(usage.account("codex").unwrap().billing, Billing::Unknown);
        assert!(usage.account("other").is_none());
    }
}
