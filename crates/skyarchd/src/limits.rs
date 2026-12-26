//! What an agent's account may still use, as its provider reports it: a [`Quota`], a list of
//! [`Limit`]s.
//!
//! Plans differ, and change: one has a 5-hour window and a weekly one, another only one of them,
//! others a monthly amount, a window for one model, a credit balance, or nothing at all. So a quota
//! is whatever list of limits the provider gives, zero or more, in its order, and nothing here
//! expects any of them. Everything in a limit but its ID and label is optional: what is absent
//! wasn't reported. Reading a provider's answer is each harness's own (`harness/claude.rs`,
//! `harness/codex.rs`); a kind of limit it doesn't know keeps the provider's name.
//!
//! A full reading replaces the list ([`Quota::replace`]); an update that carries some of the
//! limits, as both harnesses send during a turn, changes only those ([`Quota::update`]). Times are
//! in seconds since 1970.

use serde::{Deserialize, Serialize};

/// From this share of a limit on, it is near, unless the provider says when.
const NEAR: f64 = 80.0;
/// A limit not read again for this long after its reset is taken to be gone.
const GONE_AFTER_RESET: i64 = 7 * DAY;
/// The same for one that doesn't reset, since it was read.
const GONE_AFTER_READING: i64 = 30 * DAY;
const DAY: i64 = 24 * 60 * 60;

/// Who pays for what an agent uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Billing {
    /// A subscription, whose limits are the quota's.
    Subscription,
    /// Paid by use (an API key, a cloud platform's account): there are no windows, and what it
    /// costs is in the spend (spend.rs).
    PayPerUse,
    /// Nobody is signed in.
    SignedOut,
    /// Not known yet.
    #[default]
    #[serde(other)]
    Unknown,
}

/// How a limit stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Ok,
    /// Nearly used up.
    Near,
    /// Used up.
    Reached,
    /// Not known: the provider doesn't say, or it has reset since it was read.
    #[default]
    #[serde(other)]
    Unknown,
}

impl State {
    /// From the share used, in percent.
    pub fn of(percent: Option<f64>) -> State {
        match percent {
            Some(p) if p >= 100.0 => State::Reached,
            Some(p) if p >= NEAR => State::Near,
            Some(_) => State::Ok,
            None => State::Unknown,
        }
    }
}

/// What a limit covers when it isn't everything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Covers {
    /// `model`, `feature`, or `other` when the provider doesn't say what its name is of.
    pub kind: String,
    /// The provider's name for it: `Fable`.
    pub name: String,
}

/// One limit.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    /// The provider's name for it, the same in every reading.
    pub id: String,
    /// For people: `5 hours`, `Weekly`, `Weekly (Fable)`, `Credits`.
    pub label: String,
    /// The window's length. None: it isn't a window, or the provider doesn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_minutes: Option<u64>,
    /// What it covers; None: everything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covers: Option<Covers>,
    /// The share used, in percent. It may pass 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<f64>,
    /// Amounts, in `unit`: used, the most there is, and left (a credit balance has only that).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<f64>,
    /// `credits`, `requests`, `tokens`, or a currency's code: `USD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// There is no maximum.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlimited: bool,
    /// It is drawn on only once the plan's own limits are used up: credits, extra paid usage.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub beyond_plan: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
    /// It has reset since it was read, so how much of it is used isn't known.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_reset: bool,
    #[serde(default)]
    pub state: State,
    /// When it was read.
    #[serde(default)]
    pub read_at: i64,
}

impl Limit {
    /// Whether a limit not seen since `read_at` is taken to be gone.
    fn gone(&self, now: i64) -> bool {
        match self.resets_at {
            Some(resets) => {
                let window = self.window_minutes.map_or(0, |m| m as i64 * 60);
                now > resets + window.max(GONE_AFTER_RESET)
            }
            None => now > self.read_at + GONE_AFTER_READING,
        }
    }

    /// The limit as it stands at `now`: one that has reset since it was read is no longer used as
    /// it was, and how much of it is used again isn't known.
    fn at(&self, now: i64) -> Limit {
        let mut limit = self.clone();
        if limit.resets_at.is_some_and(|resets| resets <= now) {
            limit.used_percent = None;
            limit.used = None;
            limit.left = None;
            limit.resets_at = None;
            limit.has_reset = true;
            limit.state = State::Unknown;
        }
        limit
    }
}

/// What a harness's module read from its provider.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    pub billing: Billing,
    /// The plan, in words: `Claude Team`, `ChatGPT Plus`.
    pub plan: Option<String>,
    pub limits: Vec<Limit>,
    /// Whether `limits` are all there are; otherwise the ones that changed.
    pub full: bool,
}

/// An agent's quota as last read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Quota {
    #[serde(default)]
    pub billing: Billing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default)]
    pub limits: Vec<Limit>,
    /// When any of it was last read; None: never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at: Option<i64>,
}

impl Quota {
    /// Takes in a reading made at `now`.
    pub fn take(&mut self, reading: Reading, now: i64) {
        // Another account or plan: the limits known were not this one's.
        let known = |b: Billing| b != Billing::Unknown;
        let other =
            (known(reading.billing) && known(self.billing) && reading.billing != self.billing)
                || (reading.plan.is_some() && self.plan.is_some() && reading.plan != self.plan);
        if reading.full || other {
            self.limits.clear();
            self.plan = None;
        }
        if known(reading.billing) {
            self.billing = reading.billing;
        }
        self.plan = reading.plan.or(self.plan.take());
        for mut limit in reading.limits {
            limit.read_at = now;
            match self.limits.iter_mut().find(|l| l.id == limit.id) {
                Some(known) => {
                    // An update may leave out what doesn't change.
                    limit.window_minutes = limit.window_minutes.or(known.window_minutes);
                    limit.covers = limit.covers.or(known.covers.take());
                    limit.max = limit.max.or(known.max);
                    limit.unit = limit.unit.or(known.unit.take());
                    *known = limit;
                }
                None => self.limits.push(limit),
            }
        }
        self.read_at = Some(now);
    }

    /// The quota as it stands at `now`: what has reset is unknown again, and what hasn't been
    /// reported for long is left out.
    pub fn at(&self, now: i64) -> Quota {
        Quota {
            limits: self
                .limits
                .iter()
                .filter(|l| !l.gone(now))
                .map(|l| l.at(now))
                .collect(),
            ..self.clone()
        }
    }

    /// The next time a limit resets after `now`.
    pub fn next_reset(&self, now: i64) -> Option<i64> {
        self.limits
            .iter()
            .filter_map(|l| l.resets_at)
            .filter(|&resets| resets > now)
            .min()
    }

    /// The ID of the limit to show when there is room for one: the one closest to running out.
    /// Those beyond the plan count only when none of the plan's own says how it stands. Among
    /// equals, the one that resets last. None: no limit says.
    pub fn tightest(&self) -> Option<&str> {
        let told = |l: &&Limit| {
            l.used_percent.is_some() || matches!(l.state, State::Near | State::Reached)
        };
        let rank = |l: &&Limit| {
            let state = match l.state {
                State::Reached => 2,
                State::Near => 1,
                State::Ok | State::Unknown => 0,
            };
            (
                state,
                l.used_percent.unwrap_or(0.0),
                l.resets_at.unwrap_or(0),
            )
        };
        let most = |beyond: bool| {
            self.limits
                .iter()
                .filter(|l| l.beyond_plan == beyond)
                .filter(told)
                .max_by(|a, b| {
                    let (a, b) = (rank(a), rank(b));
                    a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2))
                })
        };
        most(false).or_else(|| most(true)).map(|l| l.id.as_str())
    }
}

/// A window's length in words: `5 hours`, `Daily`, `Weekly`, `Monthly`, `10 days`.
pub fn window_label(minutes: u64) -> String {
    const HOUR: u64 = 60;
    const DAY: u64 = 24 * HOUR;
    let some = |n: u64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    match minutes {
        DAY => "Daily".into(),
        m if m == 7 * DAY => "Weekly".into(),
        // A month is as long as the provider's is.
        m if (28 * DAY..=31 * DAY).contains(&m) => "Monthly".into(),
        m if (365 * DAY..=366 * DAY).contains(&m) => "Yearly".into(),
        m if m >= DAY && m % DAY == 0 => some(m / DAY, "day"),
        m if m >= HOUR && m % HOUR == 0 => some(m / HOUR, "hour"),
        m if m > 2 * DAY => some((m + DAY / 2) / DAY, "day"),
        m => some(m, "minute"),
    }
}

/// A provider's own name made readable: `self_serve_business` is `Self serve business`.
pub fn words(name: &str) -> String {
    let spaced: String = name
        .chars()
        .map(|c| if matches!(c, '_' | '-') { ' ' } else { c })
        .collect();
    let mut chars = spaced.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `label`, saying what the limit covers when that isn't everything: `Weekly (Fable)`.
pub fn label_for(label: String, covers: Option<&Covers>) -> String {
    match covers {
        Some(covers) => format!("{label} ({})", covers.name),
        None => label,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn window(id: &str, percent: f64, resets_at: i64) -> Limit {
        Limit {
            id: id.into(),
            label: id.into(),
            used_percent: Some(percent),
            resets_at: Some(resets_at),
            state: State::of(Some(percent)),
            ..Limit::default()
        }
    }

    fn reading(full: bool, plan: &str, limits: Vec<Limit>) -> Reading {
        Reading {
            billing: Billing::Subscription,
            plan: Some(plan.into()),
            limits,
            full,
        }
    }

    fn ids(quota: &Quota) -> Vec<&str> {
        quota.limits.iter().map(|l| l.id.as_str()).collect()
    }

    #[test]
    fn an_update_changes_only_its_own_limit() {
        let mut quota = Quota::default();
        let mut weekly = window("weekly", 30.0, NOW + 5 * DAY);
        weekly.window_minutes = Some(10_080);
        quota.take(
            reading(true, "Pro", vec![window("5h", 10.0, NOW + 60), weekly]),
            NOW,
        );
        quota.take(
            reading(false, "Pro", vec![window("weekly", 85.0, NOW + 5 * DAY)]),
            NOW + 10,
        );
        assert_eq!(ids(&quota), ["5h", "weekly"]);
        assert_eq!(quota.limits[0].used_percent, Some(10.0));
        assert_eq!(
            (quota.limits[0].read_at, quota.limits[1].read_at),
            (NOW, NOW + 10)
        );
        assert_eq!(quota.limits[1].state, State::Near);
        assert_eq!(quota.limits[1].window_minutes, Some(10_080));
        // One not seen before is added.
        quota.take(
            reading(false, "Pro", vec![window("new", 1.0, NOW + 60)]),
            NOW,
        );
        assert_eq!(ids(&quota), ["5h", "weekly", "new"]);
    }

    #[test]
    fn a_full_reading_replaces_the_list() {
        let mut quota = Quota::default();
        quota.take(
            reading(
                true,
                "Pro",
                vec![
                    window("5h", 10.0, NOW + 60),
                    window("weekly", 1.0, NOW + 60),
                ],
            ),
            NOW,
        );
        quota.take(
            reading(true, "Pro", vec![window("5h", 11.0, NOW + 60)]),
            NOW,
        );
        assert_eq!(ids(&quota), ["5h"]);
        quota.take(reading(true, "Pro", Vec::new()), NOW);
        assert!(quota.limits.is_empty() && quota.tightest().is_none());
        assert_eq!(quota.read_at, Some(NOW));
    }

    #[test]
    fn another_plan_or_account_starts_over() {
        let mut quota = Quota::default();
        let first = vec![
            window("5h", 90.0, NOW + 60),
            window("weekly", 50.0, NOW + 60),
        ];
        quota.take(reading(true, "Plus", first.clone()), NOW);
        // Even when the new plan is first heard of in an update.
        quota.take(
            reading(false, "Pro", vec![window("5h", 2.0, NOW + 60)]),
            NOW,
        );
        assert_eq!(
            (ids(&quota), quota.plan.as_deref()),
            (vec!["5h"], Some("Pro"))
        );
        quota.take(reading(true, "Plus", first), NOW);
        let key = Reading {
            billing: Billing::PayPerUse,
            full: true,
            ..Reading::default()
        };
        quota.take(key, NOW);
        assert_eq!(
            (quota.billing, quota.plan.clone()),
            (Billing::PayPerUse, None)
        );
        assert!(quota.limits.is_empty());
    }

    #[test]
    fn a_window_that_has_reset_is_not_shown_as_used() {
        let mut quota = Quota::default();
        quota.take(
            reading(
                true,
                "Pro",
                vec![
                    window("5h", 100.0, NOW + 60),
                    window("weekly", 40.0, NOW + DAY),
                ],
            ),
            NOW,
        );
        assert_eq!(quota.next_reset(NOW), Some(NOW + 60));
        assert_eq!(quota.at(NOW).tightest(), Some("5h"));
        let later = quota.at(NOW + 60);
        assert_eq!(
            (later.limits[0].used_percent, later.limits[0].state),
            (None, State::Unknown)
        );
        assert_eq!(later.limits[0].resets_at, None);
        assert!(later.limits[0].has_reset && !later.limits[1].has_reset);
        assert_eq!(later.tightest(), Some("weekly"));
        assert_eq!(quota.next_reset(NOW + 60), Some(NOW + DAY));
        // Never reported again: gone in the end.
        assert_eq!(ids(&quota.at(NOW + 9 * DAY)), Vec::<&str>::new());
    }

    #[test]
    fn a_balance_has_no_window() {
        let mut quota = Quota::default();
        let credits = Limit {
            id: "credits".into(),
            label: "Credits".into(),
            left: Some(12.5),
            unit: Some("credits".into()),
            beyond_plan: true,
            state: State::Ok,
            ..Limit::default()
        };
        quota.take(reading(true, "Pro", vec![credits]), NOW);
        let shown = quota.at(NOW + DAY);
        assert_eq!(shown.limits[0].left, Some(12.5));
        // Nothing to say about how close it is to running out.
        assert_eq!(shown.tightest(), None);
        let json = serde_json::to_value(&shown.limits[0]).unwrap();
        assert!(json.get("used_percent").is_none() && json.get("resets_at").is_none());
    }

    #[test]
    fn the_tightest_limit_is_the_plans_own() {
        let mut extra = window("extra", 99.0, NOW + 60);
        extra.beyond_plan = true;
        let mut quota = Quota::default();
        quota.take(
            reading(
                true,
                "Pro",
                vec![
                    extra,
                    window("5h", 20.0, NOW + 60),
                    window("weekly", 70.0, NOW + 60),
                ],
            ),
            NOW,
        );
        assert_eq!(quota.tightest(), Some("weekly"));
    }

    #[test]
    fn a_window_is_named_by_its_length() {
        for (minutes, label) in [
            (300, "5 hours"),
            (60, "1 hour"),
            (90, "90 minutes"),
            (1440, "Daily"),
            (10_080, "Weekly"),
            (14_400, "10 days"),
            (43_200, "Monthly"),
            (44_640, "Monthly"),
            (43_830, "Monthly"),
            (525_600, "Yearly"),
        ] {
            assert_eq!(window_label(minutes), label);
        }
        assert_eq!(words("self_serve_business"), "Self serve business");
    }

    #[test]
    fn what_a_later_version_wrote_still_reads() {
        let quota: Quota = serde_json::from_str(
            r#"{"billing":"barter","limits":[{"id":"x","label":"X","state":"odd","new":1}]}"#,
        )
        .unwrap();
        assert_eq!(quota.billing, Billing::Unknown);
        assert_eq!(quota.limits[0].state, State::Unknown);
    }
}
