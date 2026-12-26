//! The audit log: one JSON line per request, at `$XDG_STATE_HOME/skyarch/audit.jsonl`.
//!
//! Each request gets two records with the same `id`: `begin`, written before anything happens,
//! says who asked (the actor the request names, and the process on the other end of the socket)
//! and what; `end` says how it ended. A `begin` without an `end` is a request the daemon didn't
//! finish: stopped by the kill switch, or crashed. An action also gets a `policy` record between
//! them (its tier, why, and what it was done to) and, if it needed approval, an `approval`
//! record (which approval, what it was about, the answer, how it was given and by which program).
//!
//! No text that somebody typed is in it, nor what a terminal or a field holds: it may be a password.
//! Of such a text the log has its length, and no more, as a short one can be guessed from a hash. An error
//! is recorded in the program's own words ([`Stopped::logged`]) or not at all. Searches, requests, a
//! tool's parameters and what follows a web address's host are left out the same way ([`summary`]).
//!
//! What no request does has a record of its own without an `id` ([`aside`]): who stopped a request, an
//! answer to an approval that wasn't taken, a harness's call that came after its request had ended.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use skyarch_apps::Apps;
use skyarch_skills::digest;
use skyarch_tools::Action;
use skyarch_tools::control::Call;
use skyarch_wayland::KeyCombo;

use crate::chats::Stopped;
use crate::numbers;

/// Recorded for an error in other words than the program's own.
const UNLOGGED: &str = "not recorded, as its words may repeat what was typed or shown";

/// The process on the other end of a control connection, as the kernel reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    /// Its process ID.
    pub pid: u32,
    /// Its executable, if it could be read.
    pub exe: Option<PathBuf>,
}

/// The log's mode.
const PRIVATE: u32 = 0o600;

/// The open audit log.
#[derive(Debug)]
pub struct Audit {
    path: PathBuf,
    file: File,
    next: u64,
}

impl Audit {
    /// Opens the log for appending, creating its directory.
    pub fn open() -> io::Result<Audit> {
        let state = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
            .ok_or_else(|| io::Error::other("neither XDG_STATE_HOME nor HOME is set"))?;
        let audit = Audit::open_in(&state.join("skyarch"))?;
        let _ = ASIDE.set(audit.file.try_clone()?);
        Ok(audit)
    }

    /// The log in `dir`, readable by its user alone.
    pub fn open_in(dir: &Path) -> io::Result<Audit> {
        fs::create_dir_all(dir)?;
        let path = dir.join("audit.jsonl");
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(PRIVATE)
            .open(&path)?;
        // One made by an older version, or by hand.
        if file.metadata()?.permissions().mode() & 0o777 != PRIVATE {
            file.set_permissions(fs::Permissions::from_mode(PRIVATE))?;
        }
        Ok(Audit {
            path,
            file,
            next: 0,
        })
    }

    /// Where the log is.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Records that a request is about to be carried out, before anything happens: an action cut
    /// off by the kill switch is on record too. Returns the request's audit ID for [`Audit::end`].
    /// `parent` is the request this one is part of: the actions the agent plans for an `ask`.
    pub fn begin(
        &mut self,
        actor: &str,
        peer: &Peer,
        call: &Call,
        parent: Option<&str>,
    ) -> io::Result<String> {
        self.next += 1;
        // By the run, not its process, whose ID another run may get again.
        let id = format!("{}-{}", numbers::run(), self.next);
        let mut record = json!({
            "id": id,
            "event": "begin",
            "time_ms": now_ms(),
            "actor": actor,
            "peer": { "pid": peer.pid, "exe": peer.exe },
            "call": summary(call),
        });
        if let Some(parent) = parent {
            record["parent"] = json!(parent);
        }
        self.write(record)?;
        Ok(id)
    }

    /// Records how the request `id` ended: `state` tells an action the person declined from one
    /// that failed.
    pub fn end(
        &mut self,
        id: &str,
        outcome: Result<(), Stopped>,
        took: Duration,
    ) -> io::Result<()> {
        let mut record = json!({
            "id": id,
            "event": "end",
            "time_ms": now_ms(),
            "ok": outcome.is_ok(),
            "took_ms": took.as_millis() as u64,
        });
        if let Err(stopped) = outcome {
            record["error"] = json!(stopped.logged.unwrap_or(UNLOGGED));
            record["state"] = json!(stopped.state);
        }
        self.write(record)
    }

    /// Records something about the request `id` between its `begin` and `end`: the policy's
    /// judgement (`policy`), the person's answer to an approval (`approval`). `fields` is a JSON
    /// object.
    pub fn note(&mut self, id: &str, event: &str, fields: Value) -> io::Result<()> {
        let mut record = json!({
            "id": id,
            "event": event,
            "time_ms": now_ms(),
        });
        if let (Some(record), Value::Object(fields)) = (record.as_object_mut(), fields) {
            record.extend(fields);
        }
        self.write(record)
    }

    /// Appends one line, unbuffered: once written it survives the daemon being killed.
    fn write(&mut self, record: Value) -> io::Result<()> {
        let mut line = record.to_string();
        line.push('\n');
        self.file.write_all(line.as_bytes())
    }
}

/// The log, for [`aside`]: the one that holds [`Audit`] may be waiting for the person.
static ASIDE: OnceLock<File> = OnceLock::new();

/// Records something `peer` did that belongs to no request's records. Nothing is done after it, so
/// a log that can't be written is only complained about.
pub fn aside(event: &str, peer: Option<&Peer>, fields: Value) {
    let Some(mut file) = ASIDE.get() else {
        return;
    };
    // Appended in one write, so that it stands on a line of its own among the others.
    let line = format!("{}\n", aside_record(event, peer, fields));
    if let Err(e) = file.write_all(line.as_bytes()) {
        eprintln!("skyarchd: cannot write the audit log: {e}");
    }
}

fn aside_record(event: &str, peer: Option<&Peer>, fields: Value) -> Value {
    let mut record = json!({
        "event": event,
        "time_ms": now_ms(),
        "peer": peer.map(|p| json!({ "pid": p.pid, "exe": p.exe })),
    });
    if let (Some(record), Value::Object(fields)) = (record.as_object_mut(), fields) {
        record.extend(fields);
    }
    record
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// The call as recorded: what is asked for, without the words that may be private. Of typed text,
/// requests, searches and a tool's parameters that is their length, of a key that types a character
/// that it did, of a web address its host, of a list how long it is, of a skill its hash, of an app the one that opens, and of
/// a control its role (the action's `policy` record names it, where that is no field's text). The
/// actions planned from a request are recorded on their own.
pub fn summary(call: &Call) -> Value {
    summary_with(call, |query| {
        Apps::load().find(query).map(|app| app.id.clone())
    })
}

/// The same, `opens` telling which app a launch opens.
fn summary_with(call: &Call, opens: impl Fn(&str) -> Option<String>) -> Value {
    let chars = |text: &str| text.chars().count();
    let action = match call {
        Call::Ask { text, skill } => {
            return json!({ "call": "ask", "chars": chars(text), "skill": skill });
        }
        Call::Context { text } => return json!({ "call": "context", "chars": chars(text) }),
        Call::Lookup { what, query } => {
            return json!({ "call": "lookup", "what": what, "chars": chars(query) });
        }
        Call::Settings { query } => return json!({ "call": "settings", "chars": chars(query) }),
        Call::Questions { questions } => {
            let questions: Vec<Value> = questions
                .iter()
                .map(|q| {
                    json!({
                        "chars": chars(&q.question),
                        "choices": q.choices.len(),
                        "several": q.several,
                        "text": q.text,
                    })
                })
                .collect();
            return json!({ "call": "questions", "questions": questions });
        }
        Call::ReadPage { url, part } => {
            return json!({ "call": "read_page", "url": host(url), "chars": chars(url), "part": part });
        }
        Call::Todo { items } => return json!({ "call": "todo", "items": items.len() }),
        Call::Act { action } => action,
        other => return serde_json::to_value(other).unwrap_or(Value::Null),
    };
    let mut record = match action {
        Action::Type { text } => json!({ "chars": chars(text) }),
        Action::Key { combos } => {
            json!({ "combos": combos.iter().map(|c| key(c)).collect::<Vec<_>>() })
        }
        Action::Activate { control, at } => json!({ "control": role(control), "at": at }),
        Action::Launch { query, .. } => match opens(query) {
            Some(app) => json!({ "app": app }),
            None => json!({ "app": null, "chars": chars(query) }),
        },
        Action::Open { url } => json!({ "url": host(url), "chars": chars(url) }),
        Action::Tool {
            skill,
            tool,
            params,
        } => {
            let params: Vec<Value> = params
                .iter()
                .map(|(name, value)| {
                    let length = value
                        .as_str()
                        .map_or_else(|| value.to_string().len(), chars);
                    json!({ "name": name, "chars": length })
                })
                .collect();
            json!({ "skill": skill, "tool": tool, "params": params })
        }
        Action::SaveSkill { id, skill, scripts } => {
            let text = |text: &str| json!({ "sha256": digest(text), "chars": chars(text) });
            let scripts: Vec<Value> = scripts
                .iter()
                .map(|script| {
                    let mut record = text(&script.text);
                    record["name"] = json!(script.name);
                    record
                })
                .collect();
            json!({ "id": id, "skill": text(skill), "scripts": scripts })
        }
        // An ID is public; anything else is somebody's words.
        Action::Install { app } => match skyarch_software::is_app_id(app) {
            true => json!({ "app": app }),
            false => json!({ "app": null, "chars": chars(app) }),
        },
        // The rest of it is noted once it is fetched (vendor.rs).
        Action::InstallScript {
            name,
            address,
            arguments,
        } => json!({
            "address": host(address),
            "chars": chars(name),
            "arguments": arguments.len(),
        }),
        // Which programs run is noted once it is judged, if none of the words are the person's (commands.rs).
        Action::Run {
            command,
            minutes,
            window,
            ..
        } => json!({
            "window": window,
            "chars": chars(command),
            "lines": command.lines().count(),
            "minutes": minutes,
        }),
        Action::Develop {
            task,
            skyarch,
            icons,
            skill,
            ..
        } => json!({
            "chars": chars(task),
            "lines": task.lines().count(),
            "skyarch": skyarch,
            "icons": icons,
            "skill": skill,
        }),
        Action::Remove { app, data } => match skyarch_software::is_app_id(app) {
            true => json!({ "app": app, "data": data }),
            false => json!({ "app": null, "chars": chars(app), "data": data }),
        },
        other => serde_json::to_value(other).unwrap_or_else(|_| json!({})),
    };
    record["action"] = json!(action.name());
    json!({ "call": "act", "action": record })
}

/// A web address as recorded: its scheme and host. What follows may be a search, or a token that
/// lets whoever has it in.
fn host(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return "(no web address)".into();
    };
    let host = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
    // After a name and a password.
    let host = host.rsplit('@').next().unwrap_or_default();
    format!("{scheme}://{host}")
}

/// A control as it was named in a call, such as `button "Send"`, by its role: what the name of one
/// that can be typed into is may be told only once it is read.
fn role(control: &str) -> &str {
    control.split('"').next().unwrap_or_default().trim_end()
}

/// A key combination as recorded.
pub fn key(combo: &str) -> &str {
    match combo.parse::<KeyCombo>() {
        Ok(parsed) if parsed.types_a_character() => "(a character)",
        Ok(_) => combo,
        Err(_) => "(not a key)",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_is_not_recorded() {
        let call = Call::Act {
            action: Action::Type {
                text: "hunter2".into(),
            },
        };
        let recorded = summary(&call).to_string();
        assert!(!recorded.contains("hunter2"));
        assert!(recorded.contains(r#""chars":7"#));
        let key = Call::Act {
            action: Action::Key {
                combos: vec!["ctrl+l".into()],
            },
        };
        assert!(summary(&key).to_string().contains("ctrl+l"));
        // Letter by letter it is typed text too.
        let spelt = Call::Act {
            action: Action::Key {
                combos: ["h", "shift+u", "2", "enter", "hunter2"]
                    .map(String::from)
                    .to_vec(),
            },
        };
        assert_eq!(
            summary(&spelt)["action"]["combos"],
            json!([
                "(a character)",
                "(a character)",
                "(a character)",
                "enter",
                "(not a key)"
            ])
        );
    }

    #[test]
    fn private_words_are_not_recorded() {
        let act = |action| Call::Act { action };
        let private = "hunter2";
        let calls = [
            Call::Context {
                text: format!("log in with {private}"),
            },
            Call::Lookup {
                what: "files".into(),
                query: private.into(),
            },
            Call::Settings {
                query: private.into(),
            },
            Call::ReadPage {
                url: format!("https://example.org/{private}?q={private}"),
                part: 1,
            },
            Call::Todo {
                items: vec![skyarch_tools::control::Todo {
                    text: private.into(),
                    state: skyarch_tools::control::TodoState::Now,
                }],
            },
            act(Action::Open {
                url: format!(
                    "https://ada:{private}@example.org\\{private}?token={private}#{private}"
                ),
            }),
            act(Action::Launch {
                query: private.into(),
                settle: false,
            }),
            act(Action::Activate {
                control: format!("section \"dear {private} \\\"\""),
                at: skyarch_tools::Point { x: 1, y: 2 },
            }),
            act(Action::Tool {
                skill: "notes".into(),
                tool: "add".into(),
                params: json!({ "text": private, "to": { "a": private } })
                    .as_object()
                    .unwrap()
                    .clone(),
            }),
            act(Action::SaveSkill {
                id: "notes".into(),
                skill: format!("Say {private}."),
                scripts: vec![skyarch_tools::Script {
                    name: "add.sh".into(),
                    text: private.into(),
                }],
            }),
        ];
        let recorded = calls.map(|call| summary_with(&call, |_| None));
        for record in &recorded {
            assert!(!record.to_string().contains(private), "{record}");
        }
        assert_eq!(recorded[0], json!({ "call": "context", "chars": 19 }));
        assert_eq!(recorded[1]["what"], "files");
        assert_eq!(recorded[3]["url"], "https://example.org");
        assert_eq!(recorded[4], json!({ "call": "todo", "items": 1 }));
        assert_eq!(recorded[5]["action"]["url"], "https://example.org");
        assert_eq!(recorded[7]["action"]["control"], "section");
        let params = &recorded[8]["action"]["params"];
        assert_eq!(params[0], json!({ "name": "text", "chars": 7 }));
        assert_eq!(recorded[9]["action"]["scripts"][0]["name"], "add.sh");
        let hash = recorded[9]["action"]["skill"]["sha256"].as_str().unwrap();
        assert_eq!(hash.len(), 64);
        // What opens is told, whatever words found it.
        let launch = act(Action::Launch {
            query: "the browser".into(),
            settle: true,
        });
        let record = summary_with(&launch, |_| Some("firefox".into()));
        assert_eq!(
            record,
            json!({ "call": "act", "action": { "action": "launch", "app": "firefox" } })
        );
    }

    #[test]
    fn the_log_is_its_users_alone() {
        let dir = std::env::temp_dir().join(format!("skyarch-audit-mode-{}", std::process::id()));
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let path = Audit::open_in(&dir).unwrap().path;
        assert_eq!(mode(&path), 0o600);
        // An older version's.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        Audit::open_in(&dir).unwrap();
        assert_eq!(mode(&path), 0o600);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_no_request_does_says_who_did_it() {
        let peer = Peer {
            pid: 42,
            exe: Some("/usr/bin/busctl".into()),
        };
        let record = aside_record("stop", Some(&peer), json!({ "request": 3 }));
        assert_eq!(record["event"], "stop");
        assert_eq!(record["request"], 3);
        assert_eq!(record["peer"]["exe"], "/usr/bin/busctl");
        assert_eq!(aside_record("stop", None, json!({}))["peer"], Value::Null);
    }
}
