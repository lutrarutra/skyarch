//! What skyarch's models take of the computer, as the panel at the agent's card in the bar shows it (`panel`):
//! measured by the daemon (`ai.skyarch.Load1`, skyarchd's `bus/load.rs`) while the panel is open, and put in rows and
//! words here, apart from the widgets.
//!
//! A row for each part of voice, for each agent that works, has programs running or is the one that answers by default,
//! for the server of the models on this computer if it runs, and for skyarch itself; and the sum. What isn't known is a dash, never 0.

pub mod panel;

use std::net::IpAddr;

use serde_json::Value;

use crate::conversation::{by_name, short_model};
use crate::watch::{Agent, AgentOption, Answering, SKYARCH};

/// What isn't known, or isn't there to be measured.
const NONE: &str = "–";

/// What something takes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Uses {
    /// In bytes.
    pub memory: Option<u64>,
    /// In percent of the whole processor.
    pub processor: Option<f64>,
    /// The memory is worked out, not read.
    pub about: bool,
}

/// A part of voice: hearing, speaking, or one that this shell doesn't know.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Part {
    pub id: String,
    /// Its model's name; empty without one.
    pub name: String,
    pub loaded: bool,
    /// In how many seconds its model is let go of.
    pub frees_in: Option<u64>,
    pub state: String,
    /// It is used now.
    pub busy: bool,
    /// Why it can't work, in words.
    pub problem: String,
    pub uses: Uses,
}

/// The server of the models on this computer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Local {
    pub model: String,
    pub graphics: Option<u64>,
    pub uses: Uses,
}

/// What the daemon says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Load {
    /// The computer's memory.
    pub has: Option<u64>,
    pub voice: Vec<Part>,
    /// By the agent's ID.
    pub agents: Vec<(String, Uses)>,
    pub local: Option<Local>,
    pub skyarch: Uses,
    pub total: Uses,
}

impl Load {
    /// From what `Look` gives; None if it isn't that.
    pub fn parse(told: &str) -> Option<Load> {
        let told: Value = serde_json::from_str(told).ok()?;
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let listed = |v: &Value| v.as_array().cloned().unwrap_or_default();
        let part = |v: &Value| Part {
            id: text(&v["id"]),
            name: text(&v["name"]),
            loaded: v["loaded"] == true,
            frees_in: v["frees_in"].as_u64(),
            state: text(&v["state"]),
            busy: v["busy"] == true,
            problem: text(&v["problem"]),
            uses: Uses::parse(v),
        };
        let local = &told["local"];
        Some(Load {
            has: told["has"].as_u64(),
            voice: listed(&told["voice"]).iter().map(part).collect(),
            agents: listed(&told["agents"])
                .iter()
                .map(|v| (text(&v["id"]), Uses::parse(v)))
                .collect(),
            local: local.is_object().then(|| Local {
                model: text(&local["model"]),
                graphics: local["graphics"].as_u64(),
                uses: Uses::parse(local),
            }),
            skyarch: Uses::parse(&told["skyarch"]),
            total: Uses::parse(told.get("total")?),
        })
    }
}

impl Uses {
    fn parse(value: &Value) -> Uses {
        Uses {
            memory: value["memory"].as_u64(),
            processor: value["processor"].as_f64(),
            about: value["about"] == true,
        }
    }

    fn memory(&self) -> String {
        match self.memory {
            None => NONE.into(),
            // Worked out by differences: the last digit would say more than is known.
            Some(bytes) if self.about => format!(
                "about {}",
                size((bytes + 5_000_000) / 10_000_000 * 10_000_000)
            ),
            Some(bytes) => size(bytes),
        }
    }

    fn processor(&self) -> String {
        match self.processor {
            None => NONE.into(),
            Some(percent) if percent < 0.05 => "0 %".into(),
            Some(percent) if percent < 9.95 => format!("{percent:.1} %"),
            Some(percent) => format!("{percent:.0} %"),
        }
    }
}

/// `212 MB`, `1.2 GB`: in powers of 1000, as downloads are given.
fn size(bytes: u64) -> String {
    if bytes < 999_500_000 {
        format!("{:.0} MB", bytes as f64 / 1e6)
    } else {
        format!("{:.1} GB", bytes as f64 / 1e9)
    }
}

/// How something stands, for the dot before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stands {
    /// Not in memory, or not there.
    Away,
    Ready,
    /// It is used now.
    Busy,
    /// Nothing to say of it: skyarch itself, and the sum.
    Unsaid,
}

impl Stands {
    fn class(self) -> &'static str {
        match self {
            Stands::Away => "away",
            Stands::Ready => "ready",
            Stands::Busy => "busy",
            Stands::Unsaid => "unsaid",
        }
    }
}

/// A row of the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The same for as long as it is about the same thing.
    pub id: String,
    pub title: String,
    /// Which model it is and how it stands; empty where there is nothing to say.
    pub detail: String,
    pub memory: String,
    pub processor: String,
    pub stands: Stands,
    /// It is a part of voice whose model can be let go of now.
    pub frees: bool,
}

impl Row {
    fn new(id: &str, title: &str, uses: &Uses) -> Row {
        Row {
            id: id.to_owned(),
            title: title.to_owned(),
            detail: String::new(),
            memory: uses.memory(),
            processor: uses.processor(),
            stands: Stands::Unsaid,
            frees: false,
        }
    }

    /// The row in a sentence, for a screen reader.
    pub fn spoken(&self) -> String {
        let known = |value: &str| match value {
            NONE => "not known".to_owned(),
            value => value.to_owned(),
        };
        let detail = match self.detail.is_empty() {
            true => String::new(),
            false => format!(": {}", self.detail.replace(" · ", ", ")),
        };
        if self.memory == NONE && self.processor == NONE {
            return format!("{}{detail}", self.title);
        }
        let (memory, processor) = (known(&self.memory), known(&self.processor));
        format!(
            "{}{detail}. Memory: {memory}. Processor: {processor}",
            self.title
        )
    }
}

/// The rows for `load`, with `agent` as the daemon tells of the agents.
pub fn rows(load: &Load, agent: &Agent) -> Vec<Row> {
    let mut rows: Vec<Row> = load.voice.iter().map(voice).collect();
    let mut ids: Vec<&str> = vec![&agent.default_agent];
    let working = agent.works.iter().filter(|(_, w)| !w.is_over());
    let at_work: Vec<_> = working.collect();
    ids.extend(at_work.iter().filter_map(|(_, w)| w.agent.as_deref()));
    ids.extend(load.agents.iter().map(|(id, _)| id.as_str()));
    let mut seen: Vec<&str> = Vec::new();
    for id in ids {
        if id.is_empty() || seen.contains(&id) {
            continue;
        }
        seen.push(id);
        let uses = load.agents.iter().find(|(of, _)| of == id);
        let mut row = Row::new(
            &format!("agent {id}"),
            "Agent",
            &uses.map(|(_, u)| *u).unwrap_or_default(),
        );
        let its = at_work
            .iter()
            .filter(|(_, w)| w.agent.as_deref() == Some(id));
        let (mut state, mut answering) = (None, None);
        for (request, work) in its {
            // One that does something, before one that waits for the person.
            if state != Some("working") {
                state = Some(if work.state == "asking" {
                    "waiting for you"
                } else {
                    "working"
                });
                answering = agent.answering.get(request);
            }
        }
        let (words, can) = describe(id, answering, agent);
        let state = state.unwrap_or(if can { "ready" } else { "not ready" });
        row.detail = format!("{words} · {state}");
        row.stands = match state {
            "working" => Stands::Busy,
            "not ready" => Stands::Away,
            _ => Stands::Ready,
        };
        rows.push(row);
    }
    if let Some(local) = &load.local {
        let mut row = Row::new("local", "Model on this computer", &local.uses);
        let model = short_model(&local.model);
        let (stands, words) = match model.is_empty() {
            true => (Stands::Away, "none is loaded".to_owned()),
            false => (Stands::Ready, model),
        };
        row.stands = stands;
        row.detail = match local.graphics {
            Some(bytes) => format!("{words} · and {} of graphics memory", size(bytes)),
            None => words,
        };
        rows.push(row);
    }
    rows.push(Row::new("skyarch", "skyarch itself", &load.skyarch));
    let mut total = Row::new("total", "Total", &load.total);
    total.detail = load.has.map_or_else(String::new, |has| {
        format!("of this computer's {:.0} GB", has as f64 / 1e9)
    });
    rows.push(total);
    rows
}

fn voice(part: &Part) -> Row {
    let title = match part.id.as_str() {
        "hearing" => "Listening",
        "speaking" => "Speaking",
        other => &capitalised(other),
    };
    // Nothing is measured of a model that isn't there, but the microphone's sound is worked on without it.
    let quiet = !part.loaded && part.uses.processor.is_none_or(|percent| percent < 0.05);
    let uses = Uses {
        processor: part.uses.processor.filter(|_| !quiet),
        ..part.uses
    };
    let mut row = Row::new(&part.id, title, &uses);
    let now = match part.state.as_str() {
        "listening" => Some("listening now"),
        "recognising" => Some("making out what you said"),
        "testing" => Some("testing the microphone"),
        "awaiting-stop" => Some("listening for “stop”"),
        "speaking" => Some("speaking now"),
        _ if part.busy => Some("in use"),
        _ => None,
    };
    let state = match (now, part.loaded) {
        (Some(now), _) => now.to_owned(),
        (None, true) => part.frees_in.map_or_else(|| "in memory".to_owned(), until),
        (None, false) if !part.problem.is_empty() => {
            row.detail.clone_from(&part.problem);
            row.stands = Stands::Away;
            return row;
        }
        (None, false) => "not loaded".to_owned(),
    };
    row.detail = match part.name.is_empty() {
        true => state,
        false => format!("{} · {state}", part.name),
    };
    row.stands = match (now, part.loaded) {
        (Some(_), _) => Stands::Busy,
        (None, true) => Stands::Ready,
        (None, false) => Stands::Away,
    };
    row.frees = part.loaded && !part.busy;
    row
}

/// How long a model stays, in words that don't change every second.
fn until(seconds: u64) -> String {
    match seconds.div_ceil(60) {
        0 | 1 => "freed within a minute".into(),
        minutes => format!("freed in {minutes} minutes"),
    }
}

fn capitalised(word: &str) -> String {
    let mut letters = word.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

/// Where a model runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Here,
    Near,
    Cloud,
}

impl Place {
    fn words(self) -> &'static str {
        match self {
            Place::Here => "on this computer",
            Place::Near => "on another computer near you",
            Place::Cloud => "in the cloud",
        }
    }

    /// By the address of its server.
    fn of(url: &str) -> Place {
        let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let host = match host.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or_default(),
            None => host.split(':').next().unwrap_or_default(),
        };
        let private = |ip: IpAddr| match ip {
            IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
            IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
        };
        match host.parse::<IpAddr>() {
            Ok(ip) if ip.is_loopback() => Place::Here,
            Ok(ip) if private(ip) => Place::Near,
            Ok(_) => Place::Cloud,
            Err(_) if host == "localhost" => Place::Here,
            Err(_) if host.ends_with(".local") => Place::Near,
            Err(_) => Place::Cloud,
        }
    }
}

/// `Claude Code, Opus 5.6 · in the cloud`: an agent with the model that answers, or would, and whether it can.
fn describe(id: &str, answering: Option<&Answering>, agent: &Agent) -> (String, bool) {
    let listed = agent.agents.iter().find(|a| a.id == id);
    let own = id == SKYARCH;
    let chosen = answering.and_then(|a| a.model.clone());
    let model = chosen.or_else(|| match own {
        true => [&agent.active_model, &agent.model]
            .into_iter()
            .find(|m| !m.is_empty())
            .cloned(),
        false => listed
            .and_then(AgentOption::model_by_default)
            .map(|m| m.id.clone()),
    });
    let asked = Answering {
        agent: id.to_owned(),
        model: model.clone(),
        effort: None,
        runs_on: answering.and_then(|a| a.runs_on.clone()),
    };
    let (name, called) = by_name(&asked, agent);
    let place = match own {
        true => own_place(model.as_deref(), agent),
        false => Some(harness_place(model.as_deref(), listed)),
    };
    let named = match called {
        Some(model) => format!("{name}, {model}"),
        None => name,
    };
    let words = match place {
        Some(place) => format!("{named} · {}", place.words()),
        None => format!("{named} · no model yet"),
    };
    let can = place.is_some() && listed.is_none_or(AgentOption::usable);
    (words, can)
}

/// Where a model of skyarch's own agent runs; none without one.
fn own_place(model: Option<&str>, agent: &Agent) -> Option<Place> {
    let model = model?;
    let asked = agent.active_model.is_empty() || agent.active_model == model;
    let server = Some(agent.model_server.as_str()).filter(|url| asked && !url.is_empty());
    let option = agent.models.iter().find(|m| m.name == model);
    Some(match (option, server) {
        (Some(option), _) if !option.remote => Place::Here,
        (_, Some(server)) => Place::of(server),
        _ => Place::Cloud,
    })
}

/// Where one of a harness's runs: at its maker's, unless it is of a server that was added.
fn harness_place(model: Option<&str>, agent: Option<&AgentOption>) -> Place {
    let provider = model
        .and_then(|m| m.split_once('/'))
        .map(|(provider, _)| provider);
    let listed = agent
        .zip(provider)
        .and_then(|(agent, provider)| agent.providers.iter().find(|(id, _, _)| id == provider));
    let url = listed.and_then(|(_, _, url)| url.as_deref());
    url.map_or(Place::Cloud, Place::of)
}

#[cfg(test)]
pub mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::runs::nth;
    use crate::watch::{AgentModel, ModelOption, Worked};

    /// What the daemon says with both models of voice loaded, and Claude Code at work.
    pub fn told() -> Value {
        json!({
            "has": 16_137_000_000_u64,
            "voice": [
                { "id": "hearing", "name": "Whisper base, English", "loaded": true, "frees_in": 272,
                  "state": "ready", "busy": false, "problem": "", "memory": 163_400_000,
                  "processor": 0.0, "about": true },
                { "id": "speaking", "name": "Harper", "loaded": true, "frees_in": null,
                  "state": "speaking", "busy": true, "problem": "", "memory": 229_000_000,
                  "processor": 11.7, "about": true },
            ],
            "agents": [{ "id": "claude-code", "memory": 312_000_000, "processor": 2.34, "about": false }],
            "local": null,
            "skyarch": { "memory": 96_000_000, "processor": 0.4, "about": false },
            "total": { "memory": 800_400_000, "processor": 14.4, "about": false },
        })
    }

    pub fn agent() -> Agent {
        let claude = AgentOption {
            id: "claude-code".into(),
            name: "Claude Code".into(),
            installed: true,
            signed_in: Some(true),
            models: vec![AgentModel {
                id: "opus".into(),
                name: "Opus 5.6".into(),
                default: true,
                ..AgentModel::default()
            }],
            ..AgentOption::default()
        };
        Agent {
            running: true,
            default_agent: "claude-code".into(),
            agents: vec![claude],
            ..Agent::default()
        }
    }

    fn shown(told: &Value, agent: &Agent) -> Vec<Row> {
        rows(&Load::parse(&told.to_string()).unwrap(), agent)
    }

    fn row(rows: &[Row], id: &str) -> Row {
        rows.iter().find(|r| r.id == id).unwrap().clone()
    }

    #[test]
    fn each_model_has_a_row() {
        let rows = shown(&told(), &agent());
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "hearing",
                "speaking",
                "agent claude-code",
                "skyarch",
                "total"
            ]
        );
        let hearing = row(&rows, "hearing");
        assert_eq!(hearing.title, "Listening");
        assert_eq!(hearing.detail, "Whisper base, English · freed in 5 minutes");
        assert_eq!(
            (hearing.memory.as_str(), hearing.processor.as_str()),
            ("about 160 MB", "0 %")
        );
        assert_eq!((hearing.stands, hearing.frees), (Stands::Ready, true));
        // One that is used can't be let go of.
        let speaking = row(&rows, "speaking");
        assert_eq!(speaking.detail, "Harper · speaking now");
        assert_eq!((speaking.stands, speaking.frees), (Stands::Busy, false));
        assert_eq!(speaking.processor, "12 %");
        let claude = row(&rows, "agent claude-code");
        assert_eq!(
            claude.detail,
            "Claude Code, Opus 5.6 · in the cloud · ready"
        );
        assert_eq!(
            (claude.memory.as_str(), claude.processor.as_str()),
            ("312 MB", "2.3 %")
        );
        let total = row(&rows, "total");
        assert_eq!(
            (total.memory.as_str(), total.detail.as_str()),
            ("800 MB", "of this computer's 16 GB")
        );
        assert_eq!(
            hearing.spoken(),
            "Listening: Whisper base, English, freed in 5 minutes. Memory: about 160 MB. Processor: 0 %"
        );
    }

    #[test]
    fn what_is_not_loaded_or_not_known_is_a_dash() {
        let mut told = told();
        for part in [0, 1] {
            told["voice"][part] = json!({ "id": (["hearing", "speaking"][part]), "name": "One",
                "loaded": false, "frees_in": null, "state": "ready", "busy": false, "problem": "",
                "memory": null, "processor": 0.0, "about": false });
        }
        told["voice"][1]["problem"] = json!("Answers aren't spoken");
        told["agents"] = json!([]);
        let rows = shown(&told, &agent());
        let hearing = row(&rows, "hearing");
        assert_eq!(hearing.detail, "One · not loaded");
        assert_eq!(
            (hearing.memory.as_str(), hearing.processor.as_str()),
            ("–", "–")
        );
        assert_eq!((hearing.stands, hearing.frees), (Stands::Away, false));
        assert_eq!(hearing.spoken(), "Listening: One, not loaded");
        assert_eq!(row(&rows, "speaking").detail, "Answers aren't spoken");
        let claude = row(&rows, "agent claude-code");
        assert_eq!(
            (claude.memory.as_str(), claude.processor.as_str()),
            ("–", "–")
        );
        // The first look can't tell how busy anything is.
        told["skyarch"]["processor"] = Value::Null;
        let skyarch = row(&shown(&told, &agent()), "skyarch");
        assert_eq!(skyarch.processor, "–");
        assert!(
            skyarch
                .spoken()
                .ends_with("Memory: 96 MB. Processor: not known")
        );
        assert_eq!(Load::parse("nonsense"), None);
        assert_eq!(Load::parse("{}"), None);
    }

    #[test]
    fn agents_at_work_show_what_they_run_on() {
        let mut agent = agent();
        let work = |agent: &str, state: &str| Worked {
            agent: Some(agent.into()),
            state: state.into(),
            ..Worked::default()
        };
        agent.works = BTreeMap::from([
            (nth(1), work("claude-code", "asking")),
            (nth(2), work("claude-code", "thinking")),
            (nth(3), work("skyarch", "asking")),
            (nth(4), work("codex", "done")),
        ]);
        agent.active_model = "local/Qwen4-35B-Q4_K_M".into();
        agent.models = vec![ModelOption {
            name: agent.active_model.clone(),
            server: "local".into(),
            remote: false,
            vision: true,
        }];
        let mut told = told();
        told["local"] = json!({ "model": "Qwen4-35B-Q4_K_M", "memory": 21_300_000_000_u64,
            "processor": 40.2, "about": false, "graphics": 5_100_000_000_u64 });
        let rows = shown(&told, &agent);
        let claude = row(&rows, "agent claude-code");
        assert_eq!(
            claude.detail,
            "Claude Code, Opus 5.6 · in the cloud · working"
        );
        assert_eq!(claude.stands, Stands::Busy);
        let own = row(&rows, "agent skyarch");
        assert_eq!(
            own.detail,
            "skyarch, Qwen4-35B · on this computer · waiting for you"
        );
        // One whose request is over and that has nothing running is gone.
        assert!(!rows.iter().any(|r| r.id == "agent codex"));
        let local = row(&rows, "local");
        assert_eq!(local.detail, "Qwen4-35B · and 5.1 GB of graphics memory");
        assert_eq!(
            (local.memory.as_str(), local.processor.as_str()),
            ("21.3 GB", "40 %")
        );
        told["local"]["model"] = json!("");
        told["local"]["graphics"] = Value::Null;
        assert_eq!(row(&shown(&told, &agent), "local").detail, "none is loaded");
        // Without any model, skyarch's own agent can't answer.
        let none = Agent {
            running: true,
            default_agent: "skyarch".into(),
            ..Agent::default()
        };
        let own = row(&shown(&told, &none), "agent skyarch");
        assert_eq!(
            (own.detail.as_str(), own.stands),
            ("skyarch · no model yet · not ready", Stands::Away)
        );
    }

    #[test]
    fn where_a_model_runs_is_its_servers_address() {
        for (url, place) in [
            ("http://127.0.0.1:8181", Place::Here),
            ("http://[::1]:8080/v1", Place::Here),
            ("http://localhost:1234", Place::Here),
            ("http://192.168.182.1:8080", Place::Near),
            ("http://[fd00::2]:8000", Place::Near),
            ("http://gpu-box.local:8080", Place::Near),
            ("https://api.anthropic.com", Place::Cloud),
            ("http://8.8.8.8", Place::Cloud),
        ] {
            assert_eq!(Place::of(url), place, "{url}");
        }
        let codex = AgentOption {
            providers: vec![(
                "mine".into(),
                "Mine".into(),
                Some("http://127.0.0.1:1/v1".into()),
            )],
            ..AgentOption::default()
        };
        assert_eq!(harness_place(Some("mine/qwen"), Some(&codex)), Place::Here);
        assert_eq!(
            harness_place(Some("gpt-6-luna"), Some(&codex)),
            Place::Cloud
        );
        assert_eq!(harness_place(None, None), Place::Cloud);
    }

    #[test]
    fn figures_are_short_and_a_long_wait_is_in_minutes() {
        assert_eq!(size(23_900_000), "24 MB");
        assert_eq!(size(999_600_000), "1.0 GB");
        let percent = |processor| {
            Uses {
                processor: Some(processor),
                ..Uses::default()
            }
            .processor()
        };
        assert_eq!(
            [percent(0.04), percent(0.05), percent(9.96)],
            ["0 %", "0.1 %", "10 %"]
        );
        assert_eq!(
            (until(300), until(61)),
            ("freed in 5 minutes".into(), "freed in 2 minutes".into())
        );
        assert_eq!(
            (until(60), until(0)),
            (until(1), "freed within a minute".to_owned())
        );
        // A part that a newer daemon has.
        let waking = Part {
            id: "waking".into(),
            loaded: true,
            ..Part::default()
        };
        let row = voice(&waking);
        assert_eq!(
            (row.title.as_str(), row.detail.as_str()),
            ("Waking", "in memory")
        );
    }
}
