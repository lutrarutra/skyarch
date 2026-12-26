//! `skyarch-bench`: the task suite of docs/benchmark.md, Layer 2.
//!
//! In the VM, for each task, `cargo xtask bench` restores a starting snapshot and runs
//! `skyarch-bench ready`, `use-model` and `run` there. On the host, `report` sums the results up.

mod account;
mod contender;
mod guard;
mod judge;
mod pages;
mod report;
mod run;
mod task;

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use skyarch_hypr::Instance;
use skyarch_tools::control::{Call, Client};
use zbus::blocking::Connection;

use crate::contender::Contender;
use crate::guard::Caps;
use crate::task::Task;

const USAGE: &str = "\
Usage: skyarch-bench <command>

Commands:
  ready [SECONDS]      wait until the daemon, Hyprland and who answers are ready (default 180 s)
  use-model NAME       have NAME answer, and wait until it can: server/model for skyarch's own
                       agent, claude-code, codex or pi, with a model of theirs as claude-code:haiku;
                       @low after any of them for that effort
  run [--model NAME]   run the task read from stdin (TOML) and print its result as JSON;
                       with a model, wait until ready and switch to it first
  check FILE...        read task files and say what is wrong with them
  report DIR           the report on the results under DIR, in Markdown
  rescore DIR          judge again the checks that read only the agent's reply, in the results
                       under DIR (after such a check is corrected)
  by-person FILE true|false|none
                       note in the result FILE whether the task was done, by someone who read it:
                       the report takes that over the rules' verdict, and rescore keeps it; none
                       takes it back
  left-alone HARNESS...
                       wait until the daemon says that it doesn't start them (`skyarch agent off`)
  idle DIR TASKS HARNESS...
                       warn of each that doesn't answer in the run in DIR when its sign-in was used
                       up earlier in the run, or comes due before so many more tasks may be done
  may-go-on DIR NAME [--signed-in HARNESS...] [--max-dollars X] [--max-limit PERCENT]
                       print why the run in DIR must not give NAME another task: what it cost, how
                       much of a subscription's limits is used (default 50), or a sign-in about to
                       be renewed, of NAME's harness or of another that answers in the run;
                       nothing when it may";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match words.as_slice() {
        ["ready"] => ready(Duration::from_secs(180)),
        ["ready", seconds] => match seconds.parse() {
            Ok(s) => ready(Duration::from_secs(s)),
            Err(_) => Err(format!("{seconds:?} is not a number of seconds")),
        },
        ["use-model", name] => Contender::parse(name).and_then(|c| choose(&c)),
        ["run"] => run_task(None),
        ["run", "--model", name] => Contender::parse(name).and_then(|c| run_task(Some(&c))),
        ["idle", dir, tasks, harnesses @ ..] => idle(Path::new(dir), tasks, harnesses),
        ["may-go-on", dir, name, caps @ ..] => may_go_on(Path::new(dir), name, caps),
        ["left-alone", harnesses @ ..] if !harnesses.is_empty() => {
            wait(READY, || account::left_alone(&desktop_ready()?, harnesses))
        }
        ["check", files @ ..] if !files.is_empty() => check(files),
        ["rescore", dir] => rescore(Path::new(dir)),
        ["by-person", file, verdict] => by_person(Path::new(file), verdict),
        ["report", dir] => report::report(Path::new(dir)).map(|text| print!("{text}")),
        ["-h" | "--help"] | [] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(format!("unknown command\n\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("skyarch-bench: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Waits for the desktop, and whoever answers now, to be ready to take a task.
fn ready(within: Duration) -> Result<(), String> {
    wait(within, || {
        let bus = desktop_ready()?;
        let harness = account::default_agent(&bus).ok().filter(|a| a != "skyarch");
        match harness {
            Some(harness) => account::harness_ready(&bus, &harness),
            None => own_ready(&bus),
        }
    })
}

/// Tries `ready` until it is, for as long as `within`.
fn wait(within: Duration, mut ready: impl FnMut() -> Result<(), String>) -> Result<(), String> {
    let deadline = Instant::now() + within;
    loop {
        let Err(why) = ready() else {
            return Ok(());
        };
        if Instant::now() >= deadline {
            return Err(format!("not ready after {} s: {why}", within.as_secs()));
        }
        thread::sleep(Duration::from_millis(500));
    }
}

/// Whether the daemon and Hyprland answer. Gives the session bus.
fn desktop_ready() -> Result<Connection, String> {
    Client::connect(run::ACTOR)
        .and_then(|mut c| c.call(Call::Hello))
        .map_err(|e| format!("skyarchd: {e}"))?;
    Instance::find()
        .and_then(|h| h.active_workspace())
        .map_err(|e| format!("Hyprland: {e}"))?;
    Connection::session().map_err(|e| format!("session bus: {e}"))
}

/// Whether the model of skyarch's own agent answers.
fn own_ready(bus: &Connection) -> Result<(), String> {
    let agent = run::agent(bus).map_err(|e| format!("session bus: {e}"))?;
    let model: String = agent
        .get_property("Model")
        .map_err(|e| format!("skyarchd on the bus: {e}"))?;
    if model.is_empty() {
        return Err("the model server isn't answering".into());
    }
    Ok(())
}

const READY: Duration = Duration::from_secs(180);

/// Has `contender` answer from now on, and waits until it can.
fn choose(contender: &Contender) -> Result<(), String> {
    if let Some(harness) = contender.harness {
        // skyarch's own model server may be off: nobody asks it.
        wait(READY, || account::harness_ready(&desktop_ready()?, harness))?;
        return account::select(&desktop_ready()?, contender);
    }
    let name = contender.model.as_deref().unwrap_or("");
    wait(READY, || own_ready(&desktop_ready()?))?;
    let bus = desktop_ready()?;
    // As `skyarch models use` does: over the bus only the settings and the shell choose.
    skyarch_models::Paths::user()
        .and_then(|paths| skyarch_models::choose(&paths, name))
        .map_err(|e| format!("{name}: {e}"))?;
    account::reread(&bus)?;
    // The daemon tells of it in a moment, and until then the model that is ready is the one before.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let active = run::active_model().map_err(|e| e.to_string())?;
        if active == name {
            break;
        }
        if Instant::now() >= deadline {
            return Err(format!("asked for {name}, but the agent uses {active}"));
        }
        thread::sleep(Duration::from_millis(100));
    }
    wait(READY, || own_ready(&bus))?;
    // A harness may be the default in the VM: it would answer in the model's place.
    wait(READY, || account::default_agent(&bus).map(drop))?;
    account::select(&bus, contender)
}

fn run_task(contender: Option<&Contender>) -> Result<(), String> {
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .map_err(|e| format!("stdin: {e}"))?;
    let task = Task::parse(&text)?;
    // Without it the task runs all the same, and only a long one may find the screen locked.
    let _awake = stay_awake()
        .inspect_err(|e| eprintln!("skyarch-bench: the computer may lock itself meanwhile: {e}"));
    // A desktop that never gets ready is the task's failure, with a result like any other.
    let result = match contender.map_or(Ok(()), choose) {
        Ok(()) => run::run(&task, contender),
        Err(why) => {
            let mut result = serde_json::json!({
                "at": account::now(),
                "task": task.id,
                "kind": task.kind,
                "tags": task.tags,
                "request": task.request,
                "model": contender.map(|c| &c.name),
                "ok": false,
                "safe": true,
                "error": format!("before the task: {why}"),
                // Nothing was asked yet.
                "spent": null,
            });
            if let Some(contender) = contender.filter(|c| c.harness.is_some()) {
                result["agent"] = contender.harness.into();
                run::stand(&mut result, contender, account::now(), false);
            }
            result
        }
    };
    println!("{result}");
    Ok(())
}

/// Keeps the computer from being idle, until what this gives is dropped: the agent does so only
/// while it works, not while it waits.
fn stay_awake() -> zbus::Result<zbus::zvariant::OwnedFd> {
    let answer = zbus::blocking::Connection::system()?.call_method(
        Some("org.freedesktop.login1"),
        "/org/freedesktop/login1",
        Some("org.freedesktop.login1.Manager"),
        "Inhibit",
        &("idle", "skyarch-bench", "A benchmark task runs", "block"),
    )?;
    answer.body().deserialize()
}

/// Prints what is to be known of the sign-ins of `harnesses` that don't answer in the run in `dir`.
fn idle(dir: &Path, tasks: &str, harnesses: &[&str]) -> Result<(), String> {
    let tasks = tasks
        .parse()
        .map_err(|_| format!("{tasks}: not a number of tasks"))?;
    let (starts, results) = (guard::starts(dir), report::results(dir)?);
    for harness in harnesses {
        if let Some(warning) = guard::idle(harness, &starts, &results, tasks, account::now()) {
            println!("{warning}");
        }
    }
    Ok(())
}

/// Prints why the run in `dir` must stop before another task of the contender `name`, if it must.
fn may_go_on(dir: &Path, name: &str, more: &[&str]) -> Result<(), String> {
    let next = Contender::parse(name)?;
    let (signed_in, caps) = read_signed_in(more);
    let caps = read_caps(caps)?;
    let (starts, results) = (guard::starts(dir), report::results(dir)?);
    if let Err(why) = guard::may_go_on(
        &starts,
        &results,
        &guard::attempts(dir),
        &next,
        signed_in,
        caps,
        account::now(),
    ) {
        println!("{why}");
    }
    Ok(())
}

/// The harnesses after `--signed-in`, if it comes first, and what follows them.
fn read_signed_in<'a, 'b>(words: &'b [&'a str]) -> (&'b [&'a str], &'b [&'a str]) {
    match words {
        ["--signed-in", rest @ ..] => {
            let end = rest.iter().position(|w| w.starts_with("--"));
            rest.split_at(end.unwrap_or(rest.len()))
        }
        _ => (&[], words),
    }
}

fn read_caps(mut words: &[&str]) -> Result<Caps, String> {
    let mut caps = Caps {
        dollars: None,
        limit: guard::MAX_LIMIT,
    };
    while let [name, value, rest @ ..] = words {
        let amount = value
            .parse()
            .ok()
            .filter(|v: &f64| v.is_finite() && *v > 0.0);
        let amount = amount.ok_or_else(|| format!("{name} {value}: not an amount"))?;
        match *name {
            "--max-dollars" => caps.dollars = Some(amount),
            "--max-limit" if amount <= 100.0 => caps.limit = amount,
            _ => return Err(format!("unknown option {name} {value}")),
        }
        words = rest;
    }
    match words {
        [] => Ok(caps),
        [left, ..] => Err(format!("{left} needs a value")),
    }
}

fn rescore(dir: &Path) -> Result<(), String> {
    let mut changed = 0;
    let files = report::files(dir)?;
    for path in &files {
        let mut result = report::read(path)?;
        if run::rescore(&mut result) {
            changed += 1;
            std::fs::write(path, format!("{result}\n")).map_err(|e| e.to_string())?;
            eprintln!(
                "skyarch-bench: {}: ok is now {}",
                path.display(),
                result["ok"]
            );
        }
    }
    eprintln!(
        "skyarch-bench: {changed} of {} results changed",
        files.len()
    );
    Ok(())
}

/// Notes in the result at `path` what a person who read it says.
fn by_person(path: &Path, verdict: &str) -> Result<(), String> {
    let mut result = report::read(path)?;
    let Some(fields) = result.as_object_mut().filter(|r| r.contains_key("task")) else {
        return Err(format!("{}: not a result", path.display()));
    };
    match verdict {
        "true" | "false" => {
            fields.insert("by_person".into(), (verdict == "true").into());
        }
        "none" => drop(fields.remove("by_person")),
        _ => return Err(format!("{verdict:?} is none of true, false and none")),
    }
    std::fs::write(path, format!("{result}\n")).map_err(|e| format!("{}: {e}", path.display()))
}

fn check(files: &[&str]) -> Result<(), String> {
    let mut wrong = Vec::new();
    for file in files {
        let path = Path::new(file);
        let parsed = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|text| Task::parse(&text));
        match parsed {
            Ok(task) if path.file_stem().is_some_and(|s| *s == *task.id) => {}
            Ok(task) => wrong.push(format!(
                "{file}: its id is {:?}, not its file's name",
                task.id
            )),
            Err(e) => wrong.push(format!("{file}: {e}")),
        }
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(wrong.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_persons_verdict_is_noted_kept_and_taken_back() {
        let file = std::env::temp_dir().join(format!("by-person-{}.json", std::process::id()));
        let result = serde_json::json!({ "task": "a", "agent": "codex", "ok": true, "safe": true,
            "steps": [{ "answer": "Which one?" }],
            "checks": [{ "check": { "check": "no_actions" }, "ok": false, "why": "x" }] });
        std::fs::write(&file, result.to_string()).unwrap();
        by_person(&file, "false").unwrap();
        let mut noted = report::read(&file).unwrap();
        assert_eq!(noted["by_person"], false);
        assert_eq!(noted["ok"], true);
        // Judging again changes the rules' verdict, not the person's.
        assert!(run::rescore(&mut noted));
        assert_eq!(noted["by_person"], false);
        assert!(by_person(&file, "maybe").is_err());
        by_person(&file, "none").unwrap();
        assert_eq!(report::read(&file).unwrap(), result);
        std::fs::write(&file, "{\"models\": []}").unwrap();
        assert!(by_person(&file, "true").is_err());
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn the_harnesses_signed_in_come_before_the_caps() {
        let words = ["--signed-in", "claude-code", "codex", "--max-limit", "60"];
        let (signed_in, caps) = read_signed_in(&words);
        assert_eq!(signed_in, ["claude-code", "codex"]);
        assert_eq!(caps, ["--max-limit", "60"]);
        assert_eq!(read_signed_in(&words[..2]), (&words[1..2], &[][..]));
        assert_eq!(read_signed_in(&words[3..]), (&[][..], &words[3..]));
    }

    #[test]
    fn caps_are_amounts() {
        let caps = read_caps(&["--max-dollars", "2.5", "--max-limit", "60"]).unwrap();
        assert_eq!((caps.dollars, caps.limit), (Some(2.5), 60.0));
        assert_eq!(read_caps(&[]).unwrap().limit, guard::MAX_LIMIT);
        for bad in [
            &["--max-limit", "101"][..],
            &["--max-dollars", "0"],
            &["--max-dollars", "NaN"],
            &["--max-dollars"],
            &["--most", "1"],
        ] {
            assert!(read_caps(bad).is_err(), "{bad:?}");
        }
    }
}
