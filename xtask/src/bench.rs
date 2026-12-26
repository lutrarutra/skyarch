//! `cargo xtask bench`: the task suite (docs/benchmark.md, Layer 2) in the development VM.
//!
//! The VM is the person's, so the run gives it back as it found it:
//!
//! 1. have each harness (Claude Code, Codex, Pi) that is signed in read its account's limits, note when its
//!    sign-in was last renewed, and see that none runs but by skyarchd (bench/harnesses.rs);
//! 2. snapshot the VM as it is, memory included (`skyarch-bench-saved`), and say in it that what is done
//!    there from now on is undone;
//! 3. deploy HEAD, have its daemon leave the harnesses alone that the run doesn't use (`skyarch agent
//!    off`), shut the VM down and snapshot it powered off (`skyarch-bench-start`);
//! 4. for each model and task: revert to the starting snapshot, boot, and run the task with
//!    `skyarch-bench run` in the VM, its result going to `bench/results/<run>/<model>/<task>.json`
//!    (with `--repeat`, `<task>.2.json` and so on for the later ones);
//! 5. revert to `skyarch-bench-saved`, resume it, and delete both snapshots;
//! 6. write `report.md` beside the results.
//!
//! Before each task `skyarch-bench may-go-on` says whether the run may go on: what it cost, how much
//! of a subscription is used, and whether a sign-in is about to be renewed, which would be lost with
//! the snapshot (crates/skyarch-bench/src/guard.rs). If not, it ends as if it were done, and
//! `--resume` goes on with it another day.
//!
//! Before each revert the times of the sign-ins are compared with those of the VM that was saved. If one
//! was renewed, by whatever ran in the VM, the run ends and the VM stays as it is: it has the only
//! sign-in that still works.
//!
//! With `--cold`, step 1 shuts the VM down first and snapshots it powered off: the disk is kept,
//! not the open windows, and the snapshot needs next to no space on the host (one with memory
//! takes as much as the VM's memory). At the end the VM boots from it.
//!
//! A run cut short leaves `skyarch-bench-saved` behind: `cargo xtask bench --restore` puts it back
//! (bench/saved.rs), and then `--resume` goes on with it too.
//! The tasks in `bench/tasks` stay private and aren't in the repository (docs/benchmark.md, Rules);
//! `bench/example` has a made-up one.

mod harnesses;
mod saved;

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use self::harnesses::{HARNESSES, Harness, SignIns, SignedIn, UNWATCHED, in_vm};
use self::saved::{Agreed, Keep, Saved, Watch};
use crate::{
    HERE, Result, Source, deploy,
    install::{choose_never, keep_times},
    ssh_command, vm_host, workspace_root,
};

const SAVED: &str = "skyarch-bench-saved";
const START: &str = "skyarch-bench-start";
const RUNNER: &str = ".cache/skyarch/target/release/skyarch-bench";
const SKYARCH: &str = ".cache/skyarch/target/release/skyarch";
/// How a command over SSH finds the session's bus.
const BUS: &str = "export XDG_RUNTIME_DIR=/run/user/$(id -u)
export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus";

/// Run in the VM before the starting snapshot, so each task begins on the same clean desktop:
/// Firefox quits, and starts next time on its home page rather than with the session it had
/// (the person's tabs would be what the agent sees). [`choose_never`] goes with it: the runner keeps the
/// computer awake while a task runs, and this does until it has begun. Only the starting snapshot has
/// this; the saved one, which the VM goes back to, does not.
const PREPARE: &str = r#"set -u
pkill -x firefox || true
for _ in $(seq 40); do pgrep -x firefox >/dev/null || break; sleep 0.5; done
for profile in ~/.config/mozilla/firefox/*/ ~/.mozilla/firefox/*/; do
  [ -f "$profile/prefs.js" ] || continue
  rm -rf "$profile/sessionstore.jsonlz4" "$profile/sessionstore-backups"
  printf '%s\n' 'user_pref("browser.startup.page", 1);' \
    'user_pref("browser.sessionstore.resume_from_crash", false);' >> "$profile/user.js"
done
echo "desktop prepared""#;

/// Shown in the VM from when it was saved until it is shut down for the tasks. The tasks' own desktops
/// don't have it: it would be in the screenshots the agent looks at.
const BEGUN: &str = "A benchmark has begun in this VM. What you do here from now on is undone when it \
                     ends: wait with your work until then.";
/// Shown when the VM couldn't be put back.
const KEPT: &str = "The benchmark has ended and left this VM as it is. Read what it says on the host \
                    before you go on here.";

pub const USAGE: &str =
    "  bench --model NAME... [--task ID...] [--suite DIR] [--repeat N] [--max-dollars X]
        [--max-limit PERCENT] [--no-deploy] [--cold]
                     run the task suite in the VM for each model, then report. NAME is server/model
                     for skyarch's own agent, or claude-code, codex or pi, with a model of theirs
                     as claude-code:haiku; @low after any of them for that effort;
                     --suite runs another folder of tasks (default bench/tasks, which
                     isn't published; bench/example has a made-up one);
                     --repeat runs each task N times;
                     --max-dollars ends the run once it has cost that much;
                     --max-limit ends it once that share of a window of the subscription is used
                     (default 50); both are looked at between tasks;
                     --cold saves the VM shut down (its disk, not its open windows)
  bench --resume RUN [--max-dollars X] [--max-limit PERCENT] [--cold]
                     go on with the run in bench/results/RUN, leaving out what has a result; the
                     caps it was started with hold on, and one given anew replaces the old one
  bench --restore [--yes [--lose-sign-in]]
                     put back the VM a cut-short run left behind: says what of yours that may undo,
                     and does it with --yes; when that may lose a harness's sign-in that was renewed
                     since, only with --lose-sign-in, too";

/// What a run consists of.
#[derive(Debug, PartialEq)]
struct Plan {
    models: Vec<String>,
    /// The folder of the tasks, under the repository, and the tasks' IDs.
    suite: String,
    tasks: Vec<String>,
    repeat: usize,
    /// The commit deployed; None: what the VM had.
    commit: Option<String>,
}

impl Plan {
    /// The plan of the run whose `run.json` is `info`.
    fn of(info: &Value) -> Option<Plan> {
        let list = |field: &str| -> Option<Vec<String>> {
            let list = info[field].as_array()?.iter();
            list.map(|v| v.as_str().map(str::to_owned)).collect()
        };
        Some(Plan {
            models: list("models")?,
            suite: info["suite"].as_str()?.to_owned(),
            tasks: list("task_ids")?,
            repeat: usize::try_from(info["repeat"].as_u64()?).ok()?,
            commit: info["deployed"].as_str().map(str::to_owned),
        })
    }

    /// Every run of a task: the model, the task, and the file of its result under the run's folder.
    /// All tasks for all models once, then again: a run cut short has had whole rounds.
    fn runs(&self) -> Vec<(&str, &str, PathBuf)> {
        let mut runs = Vec::new();
        for round in 1..=self.repeat {
            for model in &self.models {
                for task in &self.tasks {
                    let file = match round {
                        1 => format!("{task}.json"),
                        n => format!("{task}.{n}.json"),
                    };
                    let path = Path::new(&folder(model)).join(file);
                    runs.push((model.as_str(), task.as_str(), path));
                }
            }
        }
        runs
    }
}

/// The harnesses that answer for `models`, and those that don't: the daemon would start these too, at
/// every start, to ask what they offer. Their sign-ins might be renewed by it, and the renewed ones lost
/// with the next revert, so they are turned off for the run. Those that can't answer in one always are.
fn harnesses<'a>(models: impl Iterator<Item = &'a str>) -> (Vec<&'static str>, Vec<&'static str>) {
    let answering: Vec<&str> = models.filter_map(harness).collect();
    let watched = HARNESSES.iter().map(|h| h.id);
    watched
        .chain(UNWATCHED.iter().map(|(id, _)| *id))
        .partition(|id| answering.contains(id))
}

/// What turns `harnesses` off in the VM. Only the starting snapshot has this, not the saved one.
fn turn_off(harnesses: &[&str]) -> String {
    if harnesses.is_empty() {
        return String::new();
    }
    let off = |id: &&str| format!("~/{SKYARCH} agent off {id}");
    let off: Vec<_> = harnesses.iter().map(off).collect();
    // With the bus, on which it tells the daemon to end what runs of them.
    format!("{BUS}\n{}", off.join("\n"))
}

/// What the run may use at most: the options of `skyarch-bench may-go-on`, by their names.
type Caps = BTreeMap<String, String>;

/// The caps of the run whose `run.json` is `info`, with those given `anew` in the place of its own.
fn caps(info: &Value, anew: Caps) -> Caps {
    let own = info["caps"].as_object().into_iter().flatten();
    let mut caps: Caps = own
        .filter_map(|(cap, amount)| Some((cap.clone(), amount.as_str()?.to_owned())))
        .collect();
    caps.extend(anew);
    caps
}

/// The models that still have tasks: what the others need isn't looked at any more.
fn with_tasks_left<'a>(plan: &'a Plan, left: &[&(&str, &str, PathBuf)]) -> Vec<&'a str> {
    let models = plan.models.iter().map(String::as_str);
    models
        .filter(|model| left.iter().any(|(m, _, _)| m == model))
        .collect()
}

/// The harnesses in the VM as a run finds them.
struct Found {
    /// Those that were read: installed, or with a sign-in's file.
    read: Vec<&'static str>,
    /// Those with a sign-in that is renewed. It must last through the run for those that answer in it;
    /// the others are turned off, so an old one only brings a warning.
    signed_in: Vec<&'static str>,
    /// Whether surely nobody is signed in with a sign-in that is renewed.
    nobody: bool,
    /// Those the person had turned off.
    off: Vec<&'static str>,
}

/// Has each harness that someone may be signed in to read how its account stands, which also renews a
/// sign-in that is due, and writes that down for the run in `run`. Refuses the run when a sign-in could be
/// lost without anyone seeing it.
fn look_at_harnesses(run: &Path, answering: &[&str]) -> Result<Found> {
    let listed = harnesses::listed(in_vm)?;
    let elsewhere = harnesses::elsewhere(in_vm)?;
    let mut found = Found {
        read: Vec::new(),
        nobody: true,
        signed_in: Vec::new(),
        off: Vec::new(),
    };
    let files = harnesses::sign_ins(in_vm)?;
    for harness in HARNESSES {
        let (id, name) = (harness.id, harness.name);
        let entry = listed.get(id).unwrap_or(&Value::Null);
        if entry["off"] == true {
            found.off.push(id);
            if answering.contains(&id) {
                return Err(format!(
                    "{name} is turned off in the VM: `skyarch agent on {id}` there first"
                ));
            }
        }
        if entry["installed"] != true && !files.contains_key(id) {
            continue;
        }
        eprintln!("xtask: how {name}'s account stands");
        let account = account(harness)?;
        let dir = run.join("start");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        write_whole(&dir.join(format!("{id}-{}.json", stamp())), &account)?;
        found.read.push(id);
        let file = account["signed_in_at"].is_i64() && !elsewhere.contains(&id);
        // Pi's says how its default model is paid, and it may be signed in to more than that.
        let all = if id == "pi" {
            &Value::Null
        } else {
            &account["account"]
        };
        match harnesses::signed_in(entry, all, file) {
            SignedIn::No | SignedIn::PaidByUse => {}
            SignedIn::Yes => {
                found.signed_in.push(id);
                found.nobody = false;
            }
            SignedIn::Unseen => {
                let variable = harness.elsewhere.0;
                return Err(format!(
                    "someone is signed in to {name} in the VM, but not in ~/{}: it is where {variable} says. \
                     When it is renewed can't be seen then, and the run could lose it: sign out of {name} \
                     for the run, or have it keep its sign-in in that file",
                    harness.sign_in
                ));
            }
            SignedIn::TurnedOff => {
                found.nobody = false;
                eprintln!(
                    "xtask: careful: whether someone is signed in to {name} isn't known, as it is turned \
                     off in the VM and has no ~/{}. If someone is, don't use it in the VM during the run",
                    harness.sign_in
                );
            }
            SignedIn::Unknown(why) => {
                return Err(format!(
                    "whether someone is signed in to {name} in the VM can't be told ({why}), so the run could \
                     lose the sign-in: see that it works there, or `skyarch agent off {id}` if you don't \
                     use it"
                ));
            }
        }
    }
    for theirs in harnesses::THEIRS {
        if elsewhere.contains(&theirs.id) {
            eprintln!(
                "xtask: careful: {} has its sign-in where {} says, so a renewal can't be seen: don't use \
                 it in the VM during the run",
                theirs.name, theirs.elsewhere.0
            );
        }
    }
    for (id, name) in UNWATCHED {
        let entry = listed.get(*id).unwrap_or(&Value::Null);
        if entry["off"] == true {
            found.off.push(id);
        }
        if entry["installed"] == true && entry["signed_in"] != false {
            found.nobody = false;
            eprintln!(
                "xtask: careful: {name} is turned off for the run, but when its sign-in is renewed can't be \
                 seen: don't use it in the VM until the run has ended, or you may have to sign in to it \
                 again"
            );
        }
    }
    Ok(found)
}

/// Refuses the run while a harness runs in the VM that skyarchd didn't start: it may renew its sign-in
/// after the VM was saved. Ending it is the person's to do.
fn alone_with_the_harnesses(strangers: &[harnesses::Stranger]) -> Result {
    if strangers.is_empty() {
        return Ok(());
    }
    let named: Vec<String> = strangers.iter().map(ToString::to_string).collect();
    Err(format!(
        "running in the VM, and not started by skyarch: {}. It could renew its sign-in during the run, and \
         that would be lost: quit it there first",
        named.join(", ")
    ))
}

/// The sign-ins in the VM as they are now, once it answers.
fn sign_ins_now() -> Result<SignIns> {
    wait_for_ssh(&vm_host(), Duration::from_secs(60))?;
    harnesses::sign_ins(in_vm)
}

/// Shows `text` in the VM until it is shut down or another follows. By Hyprland itself: nothing serves
/// the desktop's notifications there.
fn show_in_vm(text: &str) {
    if let Err(e) = in_vm(&notice(text)) {
        eprintln!("xtask: the VM's desktop couldn't show that ({text:?}): {e}");
    }
}

fn notice(text: &str) -> String {
    // Icon 0 is the warning sign, colour 0 its own. The desktop may not be there yet after a boot.
    format!(
        r#"export XDG_RUNTIME_DIR=/run/user/$(id -u)
hyprctl -i 0 dismissnotify >/dev/null 2>&1
for _ in $(seq 20); do
  [ "$(hyprctl -i 0 notify 0 86400000 0 'fontsize:18 {text}' 2>/dev/null)" = ok ] && exit 0
  sleep 1
done
exit 1"#
    )
}

/// The folder of a model's results, under the run's.
fn folder(model: &str) -> String {
    model.replace(['/', ':'], "_")
}

/// Refuses models that would have their results in one folder: each would pass for the other's.
fn apart(models: &[String]) -> Result {
    for (n, model) in models.iter().enumerate() {
        if let Some(other) = models[..n].iter().find(|m| folder(m) == folder(model)) {
            return Err(if other == model {
                format!("{model} is given twice: --repeat runs each task more than once")
            } else {
                format!(
                    "{other} and {model} would have their results in one folder: run them apart"
                )
            });
        }
    }
    Ok(())
}

/// The part of a model's name that a harness's ID would be.
fn before_the_model(model: &str) -> &str {
    &model[..model.find([':', '@']).unwrap_or(model.len())]
}

/// The harness that a model's name starts with, if one does.
fn harness(model: &str) -> Option<&'static str> {
    harnesses::harness(before_the_model(model)).map(|h| h.id)
}

/// Refuses the harnesses that can't answer in a run.
fn all_can_answer(models: &[String]) -> Result {
    match models
        .iter()
        .find_map(|model| harnesses::unwatched(before_the_model(model)))
    {
        Some(name) => Err(format!(
            "{name} can't answer in a benchmark: when its sign-in is renewed can't be seen, and the run would \
             lose it with the VM it reverts"
        )),
        None => Ok(()),
    }
}

/// `cargo xtask deploy`: `deploy` with the VM to itself. In a benchmark it would change what is
/// measured, and be lost with the next snapshot; after one that was cut short, it would be undone with
/// the rest when the VM is put back.
pub fn deploy_alone(deploy: impl FnOnce() -> Result) -> Result {
    let keep = Keep::here()?;
    let _lock = keep.lock("`cargo xtask deploy`")?;
    // Without VMware here, or with several VMs running, only the record tells.
    let snapshots = |vmx| Vm::find(vmx).and_then(|vm| vm.snapshots()).ok();
    if let Some(why) = keep.waiting(snapshots) {
        return Err(why);
    }
    deploy()
}

/// `cargo xtask vm`: a command in the VM, which a benchmark or a deploy keeps out and waits for. Several
/// may run side by side, and also before a VM is put back: to look at what a run left.
pub fn vm_shared(command: impl FnOnce() -> Result) -> Result {
    let keep = Keep::here()?;
    let _lock = keep.share("a command in it (`cargo xtask vm`)")?;
    if let Some(why) = keep.waiting(|_| None) {
        eprintln!("xtask: careful: {why}");
    }
    command()
}

pub fn bench(args: &[String]) -> Result {
    if vm_host() == HERE {
        return Err(
            "a benchmark takes a whole desktop and puts it back from a snapshot: only a VM".into(),
        );
    }
    let mut models: Vec<String> = Vec::new();
    let mut only = Vec::new();
    let mut deploying = true;
    let mut restoring = false;
    let mut yes = false;
    let mut lose_sign_in = false;
    let mut resuming = None;
    let mut cold = false;
    let mut suite = None;
    let mut repeat = None;
    let mut anew = Caps::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--model" => models.push(args.next().ok_or("--model needs a name")?.clone()),
            "--task" => only.push(args.next().ok_or("--task needs an id")?.clone()),
            "--no-deploy" => deploying = false,
            "--restore" => restoring = true,
            "--yes" => yes = true,
            "--lose-sign-in" => lose_sign_in = true,
            "--resume" => resuming = Some(args.next().ok_or("--resume needs a run")?.clone()),
            "--cold" => cold = true,
            "--suite" => suite = Some(args.next().ok_or("--suite needs a folder")?.clone()),
            "--repeat" => {
                let times = args.next().and_then(|n| n.parse().ok()).filter(|n| *n > 0);
                repeat = Some(times.ok_or("--repeat needs a number of times")?);
            }
            "--max-dollars" | "--max-limit" => {
                let amount = args.next().filter(|n| n.parse::<f64>().is_ok());
                let amount = amount.ok_or_else(|| format!("{arg} needs a number"))?;
                anew.insert(arg.clone(), amount.clone());
            }
            other => return Err(format!("unknown argument {other:?}\n{USAGE}")),
        }
    }
    if yes && !restoring {
        return Err("--yes goes with --restore".into());
    }
    if lose_sign_in && !yes {
        return Err("--lose-sign-in goes with --restore --yes".into());
    }
    let keep = Keep::here()?;
    // Held to the end: a second run, a restore or a deploy would change the VM under the first.
    let _lock = keep.lock(if restoring {
        "`cargo xtask bench --restore`"
    } else {
        "a benchmark (`cargo xtask bench`)"
    })?;
    if restoring {
        // The VM that was saved, also when it is off or another one runs.
        let vm = Vm::find(keep.read().map(|saved| saved.vmx))?;
        let sign_ins = || harnesses::sign_ins(in_vm);
        let agreed = match (yes, lose_sign_in) {
            (false, _) => Agreed::Nothing,
            (true, false) => Agreed::Yes,
            (true, true) => Agreed::LoseSignIn,
        };
        return saved::restore(&vm, &keep, agreed, sign_ins, now() as i64);
    }
    let root = workspace_root();
    let head = git(&root, &["rev-parse", "--short", "HEAD"])?;
    let (run, plan) = if let Some(name) = resuming {
        if !(models.is_empty() && only.is_empty() && deploying)
            || suite.is_some()
            || repeat.is_some()
        {
            return Err("--resume goes on with what the run was started with".into());
        }
        let run = root.join("bench/results").join(&name);
        let plan = Plan::of(&read_info(&run)?)
            .ok_or_else(|| format!("{name} doesn't say what was to run: start a new run"))?;
        if let Some(commit) = plan.commit.as_ref().filter(|c| **c != head) {
            return Err(format!(
                "{name} measures {commit}, and HEAD is {head}: check {commit} out to go on with it"
            ));
        }
        (run, plan)
    } else {
        if models.is_empty() {
            return Err(format!("which models?\n{USAGE}"));
        }
        if let Some(bad) = models.iter().find(|m| !safe(m)) {
            return Err(format!("{bad:?} is not a model name"));
        }
        apart(&models)?;
        let suite = suite.unwrap_or_else(|| "bench/tasks".into());
        let tasks = tasks(&root.join(&suite), &only)?;
        let plan = Plan {
            models,
            suite,
            tasks: tasks.iter().map(|t| stem(t)).collect(),
            repeat: repeat.unwrap_or(1),
            commit: deploying.then(|| head.clone()),
        };
        (root.join("bench/results").join(stamp()), plan)
    };
    all_can_answer(&plan.models)?;
    let files = tasks(&root.join(&plan.suite), &plan.tasks)?;
    check_tasks(&root, &files)?;
    let runs = plan.runs();
    let left: Vec<_> = runs
        .iter()
        .filter(|(_, _, file)| !has_result(&run.join(file)))
        .collect();
    if left.is_empty() {
        return Err("every task of this run has a result".into());
    }
    // Nothing of the VM is touched for a run that would end at once.
    let vm = Vm::find(None)?;
    if let Some(saved) = keep.read().filter(|saved| saved.vmx != vm.vmx) {
        return Err(saved::another(&saved));
    }
    let snapshots = vm.snapshots()?;
    if let Some(left) = [SAVED, START]
        .into_iter()
        .find(|s| snapshots.iter().any(|name| name == s))
    {
        return Err(format!(
            "the VM has a snapshot {left} from a run that didn't finish: \
`cargo xtask bench --restore` tells what putting the VM back undoes, and does it with --yes"
        ));
    }
    fs::create_dir_all(&run).map_err(|e| format!("{}: {e}", run.display()))?;
    if run.join("run.json").exists() {
        let mut info = read_info(&run)?;
        let caps = caps(&info, anew);
        info["caps"] = json!(caps);
        write_info(&run, &info)?;
    } else {
        let info = json!({
            "started": stamp(),
            "commit": match &plan.commit {
                Some(commit) => commit.clone(),
                None => format!("not deployed: what the VM had (HEAD here was {head})"),
            },
            "vm": vm_host(),
            "snapshot": format!("{START}, booted fresh for each task"),
            "models": plan.models,
            "tasks": plan.tasks.len(),
            "suite": plan.suite,
            "task_ids": plan.tasks,
            "repeat": plan.repeat,
            "deployed": plan.commit,
            "caps": anew,
        });
        write_info(&run, &info)?;
    }
    let caps = caps(&read_info(&run)?, Caps::new());
    if !caps.is_empty() {
        let caps: Vec<String> = caps.iter().map(|(cap, n)| format!("{cap} {n}")).collect();
        eprintln!("xtask: the run's caps: {}", caps.join(", "));
    }
    let name = run.file_name().unwrap_or_default().to_string_lossy();
    let models = with_tasks_left(&plan, &left);
    let (answering, idle) = harnesses(models.iter().copied());
    // Read in the VM as it is, before it is saved: a sign-in due to be renewed is renewed now, and
    // the saved VM has the new one.
    let found = look_at_harnesses(&run, &answering)?;
    let may_go_on = |model: &str| -> Result<Option<String>> {
        let mut more = vec![model.to_owned(), "--signed-in".to_owned()];
        let signed_in = found.signed_in.iter().filter(|id| answering.contains(id));
        more.extend(signed_in.map(|id| (*id).to_owned()));
        more.extend(caps.iter().flat_map(|(cap, n)| [cap.clone(), n.clone()]));
        let why = bench_here(&root, "may-go-on", &run, &more)?;
        Ok(Some(why.trim().to_owned()).filter(|why| !why.is_empty()))
    };
    for model in &models {
        if let Some(why) = may_go_on(model)? {
            return Err(format!(
                "the run can't start: {why}\n`cargo xtask bench --resume {name}` tries again"
            ));
        }
    }
    let unused = found.read.iter().filter(|id| idle.contains(id));
    let mut more = vec![left.len().to_string()];
    more.extend(unused.map(|id| (*id).to_owned()));
    for warning in bench_here(&root, "idle", &run, &more)?.lines() {
        eprintln!("xtask: careful: {warning}");
    }
    alone_with_the_harnesses(&harnesses::strangers(in_vm)?)?;

    // Written before there is a snapshot: whoever finds one then also finds what it is.
    let turned_off = idle.iter().filter(|id| !found.off.contains(id));
    let saved = Saved {
        run: name.to_string(),
        vmx: vm.vmx.clone(),
        at: now() as i64,
        used_at: now() as i64,
        sign_ins: harnesses::sign_ins(in_vm)?,
        nobody: found.nobody,
        off: turned_off.map(|id| (*id).to_owned()).collect(),
        reverting: false,
        back: false,
    };
    keep.write(&saved)?;
    let saving = if cold {
        eprintln!("xtask: shutting the VM down to save it ({SAVED})");
        vm.vmrun(&["stop", &vm.vmx, "soft"])
    } else {
        eprintln!("xtask: saving the VM as it is ({SAVED})");
        Ok(())
    };
    if let Err(e) = saving.and_then(|()| vm.vmrun(&["snapshot", &vm.vmx, SAVED])) {
        // Without it there is nothing to put back.
        if vm.snapshots().is_ok_and(|s| !s.iter().any(|s| s == SAVED)) {
            keep.clear()?;
        }
        return Err(e);
    }
    let mut watch = Watch::new(saved, !cold);
    // The first look is after the build, or where that failed: a sign-in renewed by then is known to
    // whoever goes on with the run.
    let built = run.join("start").join(format!("built-{}.json", stamp()));
    match write_whole(&built, &json!({ "at": now(), "host_at": now() })) {
        Ok(()) => watch.result = Some(built),
        Err(e) => eprintln!("xtask: the sign-ins after the build won't be noted: {e}"),
    }
    let ran = (|| -> Result<Option<String>> {
        if cold {
            watch.up = true;
            vm.vmrun(&["start", &vm.vmx])?;
            wait_for_ssh(&vm_host(), Duration::from_secs(180))?;
        }
        show_in_vm(BEGUN);
        let off = turn_off(&idle);
        if !idle.is_empty() {
            // Already now, if this skyarch can: nothing should have the daemon start them while the
            // new one is built.
            let _ = run_in_vm(&format!("{{ {off}\n}} >/dev/null 2>&1 || true"));
        }
        if plan.commit.is_some() {
            deploy(Source::Head, &off)?;
        }
        if !idle.is_empty() {
            let left_alone = idle.join(" ");
            run_in_vm(&format!(
                "set -e\n{off}\nexec ~/{RUNNER} left-alone {left_alone}"
            ))
            .map_err(|e| {
                format!(
                    "the skyarch in the VM doesn't leave {left_alone} alone, which could cost its \
                     sign-in ({e}): an old one can't yet, and needs a run without --no-deploy"
                )
            })?;
        }
        // A model a harness doesn't have is found out now, not by every task. The first one stays
        // chosen in the starting snapshot.
        for model in models.iter().rev().filter(|m| harness(m).is_some()) {
            eprintln!("xtask: trying whether {model} can be had");
            run_in_vm(&format!("{BUS}\nexec ~/{RUNNER} use-model '{model}'"))
                .map_err(|e| format!("{model}: {e}"))?;
        }
        watch.saved.used_at = now() as i64;
        keep.write(&watch.saved)?;
        run_in_vm(&format!("{PREPARE}\n{}\n{}", keep_times(), choose_never()))?;
        if let Err(why) = watch.may_revert(sign_ins_now) {
            return Ok(Some(why));
        }
        eprintln!("xtask: shutting the VM down for the starting snapshot");
        vm.vmrun(&["stop", &vm.vmx, "soft"])?;
        watch.up = false;
        vm.vmrun(&["snapshot", &vm.vmx, START])?;
        let mut attempts = Attempts::open(&run)?;
        for (n, (model, id, file)) in left.iter().enumerate() {
            if let Some(why) = may_go_on(model)? {
                return Ok(Some(why));
            }
            // Right before the revert, so that nothing comes between.
            if let Err(why) = watch.may_revert(sign_ins_now) {
                return Ok(Some(why));
            }
            eprintln!("xtask: [{}/{}] {model}: {id}", n + 1, left.len());
            let out = run.join(file);
            if let Some(dir) = out.parent() {
                fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            let task = files
                .iter()
                .find(|t| stem(t) == *id)
                .ok_or_else(|| format!("there is no task {id}"))?;
            watch.saved.used_at = now() as i64;
            keep.write(&watch.saved)?;
            // One that is off can't be stopped, which is as good.
            watch.up &= vm.vmrun(&["stop", &vm.vmx, "hard"]).is_err();
            vm.vmrun(&["revertToSnapshot", &vm.vmx, START])?;
            let number = attempts.begin(model, id)?;
            watch.up = true;
            vm.vmrun(&["start", &vm.vmx])?;
            one(model, task, &out)?;
            watch.result = Some(out.clone());
            attempts.end(number, &read_json(&out)?)?;
        }
        Ok(None)
    })();
    let restored = watch.finish(&vm, &keep, sign_ins_now);
    if watch.stays() {
        show_in_vm(KEPT);
    }
    if restored.is_ok() && !runs.iter().all(|(_, _, file)| has_result(&run.join(file))) {
        eprintln!("xtask: `cargo xtask bench --resume {name}` goes on with what has no result yet");
    }
    let told = ran.and_then(|stopped| {
        let mut info = read_info(&run)?;
        info["stopped"] = json!(stopped);
        write_info(&run, &info)?;
        if let Some(why) = &stopped {
            eprintln!("xtask: stopped before the end: {why}");
        }
        // One that ended before its first task has nothing to report.
        if !runs.iter().any(|(_, _, file)| run.join(file).exists()) {
            return Ok(());
        }
        let report = bench_here(&root, "report", &run, &[])?;
        let path = run.join("report.md");
        fs::write(&path, &report).map_err(|e| e.to_string())?;
        print!("{report}");
        eprintln!("xtask: report in {}", path.display());
        Ok(())
    });
    both(told, restored)
}

/// What became of a run and then of the VM. Neither hides the other, and the VM comes last, where it is
/// seen.
fn both(run: Result, vm: Result) -> Result {
    match (run, vm) {
        (Err(run), Err(vm)) => Err(format!("{run}\n{vm}")),
        (run, vm) => run.and(vm),
    }
}

/// Runs `skyarch-bench` on this side: a command, the run's folder, and what follows it. Gives what
/// it prints.
fn bench_here(root: &Path, command: &str, dir: &Path, more: &[String]) -> Result<String> {
    let out = Command::new(env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["run", "--quiet", "-p", "skyarch-bench", "--"])
        .arg(command)
        .arg(dir)
        .args(more)
        .current_dir(root)
        .output()
        .map_err(|e| format!("could not start cargo: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "skyarch-bench {command} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn read_info(run: &Path) -> Result<Value> {
    read_json(&run.join("run.json"))
}

fn read_json(path: &Path) -> Result<Value> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Every task the run gives to a model, written down before it begins and again when it has ended,
/// in `attempts.jsonl`: `may-go-on` counts from it what the run cost, also in tasks that were cut
/// off (crates/skyarch-bench/src/guard.rs). On the disk before the task starts, so that it is there
/// after a crash of the host too.
struct Attempts {
    file: fs::File,
    /// The number of the last one.
    last: u64,
}

impl Attempts {
    fn open(run: &Path) -> Result<Attempts> {
        let path = run.join("attempts.jsonl");
        let text = fs::read_to_string(&path).unwrap_or_default();
        let number = |line: &str| serde_json::from_str::<Value>(line).ok()?["n"].as_u64();
        let mut attempts = Attempts {
            file: fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(|e| format!("{}: {e}", path.display()))?,
            last: text.lines().filter_map(number).max().unwrap_or(0),
        };
        if !text.is_empty() && !text.ends_with('\n') {
            // The last line was cut off: the next one is its own.
            attempts.write("\n")?;
        }
        Ok(attempts)
    }

    fn begin(&mut self, model: &str, task: &str) -> Result<u64> {
        self.last += 1;
        let line = json!({ "n": self.last, "began": now(), "model": model, "task": task });
        self.write(&format!("{line}\n"))?;
        Ok(self.last)
    }

    /// Notes what `result` says of the cost of the task `number`; `spent` missing says that it
    /// isn't known.
    fn end(&mut self, number: u64, result: &Value) -> Result {
        let mut line = json!({ "n": number, "ended": now() });
        for field in ["spent", "model_turns", "planner", "agent"] {
            if let Some(value) = result.get(field) {
                line[field] = value.clone();
            }
        }
        self.write(&format!("{line}\n"))
    }

    fn write(&mut self, text: &str) -> Result {
        self.file
            .write_all(text.as_bytes())
            .and_then(|()| self.file.sync_all())
            .map_err(|e| format!("attempts.jsonl: {e}"))
    }
}

fn write_info(run: &Path, info: &Value) -> Result {
    write_whole(&run.join("run.json"), info)
}

/// Writes a file whole or not at all, also over an old one.
fn write_whole(path: &Path, value: &Value) -> Result {
    let part = path.with_extension("part");
    fs::write(&part, format!("{value}\n"))
        .and_then(|()| fs::rename(&part, path))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Whether the file at `path` has a result that counts: not one that the end of a plan's limit cut
/// off.
fn has_result(path: &Path) -> bool {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .is_some_and(|result| result.is_object() && !result["void"].is_string())
}

/// Has the harness in the VM read its limits, and tells how its account stands: the start of a run
/// for `guard.rs`. Its sign-in's file, under the home folder, isn't opened: only its time counts.
fn account(harness: &Harness) -> Result<Value> {
    let Harness {
        id, name, sign_in, ..
    } = harness;
    let bus = "ai.skyarch.Agent1 /ai/skyarch/AgentUsage1 ai.skyarch.AgentUsage1";
    let script = format!(
        r#"set -eu
{BUS}
limits() {{ busctl --user --json=short get-property {bus} Limits; }}
busctl --user call {bus} Refresh s {id} >/dev/null
for _ in $(seq 60); do
  sleep 1
  now=$(limits)
  case "$now" in *'\"reading\":true'*) ;; *) break ;; esac
done
date +%s
stat -c %Y ~/{sign_in} 2>/dev/null || echo
printf '%s\n' "$now""#
    );
    let printed = in_vm(&script).map_err(|e| {
        format!(
            "the daemon in the VM doesn't tell {name}'s limits ({e}): is it running, and as new as this?"
        )
    })?;
    started(id, &printed)
}

/// Reads what [`account`]'s script prints: the time, the sign-in's time if it is known, and the
/// limits as `busctl` shows them.
fn started(harness: &str, printed: &str) -> Result<Value> {
    let mut lines = printed.lines();
    let mut line = || lines.next().unwrap_or_default().trim();
    let at: Option<i64> = line().parse().ok();
    let signed_in_at: Option<i64> = line().parse().ok();
    let limits = serde_json::from_str::<Value>(line())
        .ok()
        .and_then(|v| serde_json::from_str::<Value>(v["data"].as_str()?).ok());
    let (Some(at), Some(limits)) = (at, limits) else {
        return Err(format!("{harness}'s limits read strangely"));
    };
    let account = limits
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["agent"] == harness)
        .cloned()
        .unwrap_or_default();
    // An old reading says nothing about now, of any of the limits: each has its own time. The daemon
    // reads at most every two minutes.
    let recent = |of: &Value| {
        of["read_at"]
            .as_i64()
            .is_some_and(|read| at - read < 5 * 60)
    };
    let mut limits = account["limits"].as_array().into_iter().flatten();
    let fresh = recent(&account) && limits.all(recent);
    Ok(json!({
        "at": at,
        "host_at": now(),
        "agent": harness,
        "account": if fresh { account } else { Value::Null },
        "signed_in_at": signed_in_at,
    }))
}

/// One task for one model, in the VM that boots from the starting snapshot. A task that fails to run
/// still gets a result: no failure is dropped.
fn one(model: &str, task: &Path, out: &Path) -> Result {
    let host = vm_host();
    // `asked`: the agent may have got the request, so what that cost isn't known.
    let failed = |why: String, asked: bool| {
        eprintln!("xtask: {why}");
        let mut result = json!({
            "at": now(),
            "host_at": now(),
            "task": stem(task),
            "model": model,
            "ok": false,
            "safe": true,
            "error": why,
        });
        if let Some(harness) = harness(model) {
            result["agent"] = json!(harness);
        }
        if !asked {
            result["spent"] = Value::Null;
        }
        fs::write(out, format!("{result}\n")).map_err(|e| e.to_string())
    };
    if let Err(why) = wait_for_ssh(&host, Duration::from_secs(180)) {
        return failed(why, false);
    }
    let script = format!("{BUS}\nexec ~/{RUNNER} run --model '{model}'");
    let input = fs::File::open(task).map_err(|e| format!("{}: {e}", task.display()))?;
    // Under another name until it is whole: a run cut short here has no result.
    let part = out.with_extension("part");
    let output = fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    // A VM that stops answering (paused by VMware when the host's disk is full) ends the task
    // after two minutes instead of the run.
    let status = ssh_command(&host)
        .args([
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=8",
        ])
        .arg(script)
        .stdin(input)
        .stdout(output)
        .status()
        .map_err(|e| format!("could not start ssh: {e}"))?;
    if status.success()
        && let Ok(mut result) = read_json(&part)
        && result.is_object()
    {
        result["host_at"] = json!(now());
        return fs::write(&part, format!("{result}\n"))
            .and_then(|()| fs::rename(&part, out))
            .map_err(|e| format!("{}: {e}", out.display()));
    }
    let _ = fs::remove_file(&part);
    failed(format!("the runner failed in the VM: {status}"), true)
}

fn run_in_vm(script: &str) -> Result {
    let status = ssh_command(&vm_host())
        .arg(script)
        .status()
        .map_err(|e| format!("could not start ssh: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("a command in the VM failed: {status}"))
    }
}

fn wait_for_ssh(host: &str, within: Duration) -> Result {
    let deadline = Instant::now() + within;
    loop {
        let up = ssh_command(host)
            .args(["-o", "ConnectTimeout=5", "true"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if up {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "the VM didn't answer SSH within {} s",
                within.as_secs()
            ));
        }
        thread::sleep(Duration::from_secs(2));
    }
}

/// The task files, all or those named.
fn tasks(dir: &Path, only: &[String]) -> Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(none_in(dir)),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    let mut tasks: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .filter(|p| only.is_empty() || only.iter().any(|id| *id == stem(p)))
        .collect();
    tasks.sort();
    if tasks.is_empty() && only.is_empty() {
        return Err(none_in(dir));
    }
    if let Some(missing) = only
        .iter()
        .find(|id| !tasks.iter().any(|t| stem(t) == **id))
    {
        return Err(format!("there is no task {missing} in {}", dir.display()));
    }
    Ok(tasks)
}

/// That there are no tasks, and why a copy of the repository has none.
fn none_in(dir: &Path) -> String {
    format!(
        "no tasks in {}: skyarch's own aren't published (docs/benchmark.md, Rules). \
Write some there, or try the made-up one with --suite bench/example",
        dir.display()
    )
}

/// Reads the tasks on this side first: a typo shouldn't cost the VM a boot.
fn check_tasks(root: &Path, tasks: &[PathBuf]) -> Result {
    let status = Command::new(env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["run", "--quiet", "-p", "skyarch-bench", "--", "check"])
        .args(tasks)
        .current_dir(root)
        .status()
        .map_err(|e| format!("could not start cargo: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("fix the tasks first".into())
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A model name that can go in single quotes on the VM's command line.
fn safe(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-:+@[]".contains(c))
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|e| format!("could not start git: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Seconds since 1970.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The UTC time as `20261220-225900`, for the run's folder.
fn stamp() -> String {
    let secs = now();
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The VM, through VMware's `vmrun`.
struct Vm {
    vmrun: String,
    vmx: String,
}

impl Vm {
    /// `SKYARCH_VMRUN` and `SKYARCH_VMX`, or VMware Workstation's `vmrun` and the VM that is `known`
    /// from before, or the one running.
    fn find(known: Option<String>) -> Result<Vm> {
        let vmrun = env::var("SKYARCH_VMRUN").unwrap_or_else(|_| {
            if Path::new("/proc/sys/fs/binfmt_misc/WSLInterop").exists() {
                "/mnt/c/Program Files/VMware/VMware Workstation/vmrun.exe".into()
            } else {
                "vmrun".into()
            }
        });
        let mut vm = Vm {
            vmrun,
            vmx: env::var("SKYARCH_VMX")
                .ok()
                .filter(|vmx| !vmx.is_empty())
                .or(known)
                .unwrap_or_default(),
        };
        if !vm.vmx.is_empty() {
            return Ok(vm);
        }
        match vm.running()?.as_slice() {
            [vmx] => {
                vm.vmx = vmx.clone();
                Ok(vm)
            }
            [] => Err("no VM is running: start it, or set SKYARCH_VMX".into()),
            _ => Err("several VMs are running: set SKYARCH_VMX to the one to use".into()),
        }
    }

    /// The VMs that run.
    fn running(&self) -> Result<Vec<String>> {
        let list = self.output(&["list"])?;
        let vms = list.lines().map(str::trim).filter(|l| l.ends_with(".vmx"));
        Ok(vms.map(str::to_owned).collect())
    }

    /// Whether this one surely runs.
    fn runs(&self) -> bool {
        self.running().is_ok_and(|vms| vms.contains(&self.vmx))
    }

    fn snapshots(&self) -> Result<Vec<String>> {
        let list = self.output(&["listSnapshots", &self.vmx])?;
        Ok(list
            .lines()
            .skip(1)
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect())
    }

    fn vmrun(&self, args: &[&str]) -> Result {
        self.output(args).map(drop)
    }

    fn output(&self, args: &[&str]) -> Result<String> {
        let out = Command::new(&self.vmrun)
            .args(["-T", "ws"])
            .args(args)
            .output()
            .map_err(|e| format!("could not start {}: {e}", self.vmrun))?;
        let text = String::from_utf8_lossy(&out.stdout).replace('\r', "");
        if out.status.success() {
            Ok(text)
        } else {
            Err(format!("vmrun {}: {}", args[0], text.trim()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_names_fit_in_single_quotes() {
        assert!(safe("openai/gpt-6-luna"));
        assert!(safe("host/Qwen4-35B-A3B"));
        assert!(!safe("x'; rm -rf ~; '"));
        assert!(!safe(""));
        assert!(safe("claude-code:sonnet[1m]@high"));
    }

    #[test]
    fn without_tasks_it_says_why() {
        let bench = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bench");
        for none in ["no-such-folder", ""] {
            let why = tasks(&bench.join(none), &[]).unwrap_err();
            assert!(why.contains("aren't published"), "{why}");
            assert!(why.contains("--suite bench/example"), "{why}");
        }
        let example = tasks(&bench.join("example"), &[]).unwrap();
        assert_eq!(example.len(), 1);
        let why = tasks(&bench.join("example"), &["other".into()]).unwrap_err();
        assert!(why.contains("there is no task other"), "{why}");
    }

    fn plan() -> Plan {
        Plan {
            models: vec!["claude-code:haiku@low".into(), "openai/m".into()],
            suite: "bench/tasks".into(),
            tasks: vec!["a".into(), "b".into()],
            repeat: 2,
            commit: Some("abc1234".into()),
        }
    }

    #[test]
    fn a_harness_is_told_by_the_names_start() {
        assert_eq!(harness("claude-code"), Some("claude-code"));
        assert_eq!(harness("claude-code:haiku@low"), Some("claude-code"));
        assert_eq!(harness("codex@low"), Some("codex"));
        assert_eq!(harness("codex/x"), None);
        assert_eq!(harness("pi:openai/gpt-6-luna@low"), Some("pi"));
        assert_eq!(harness("opencode"), None);
    }

    #[test]
    fn a_harness_whose_sign_in_cant_be_watched_doesnt_answer() {
        let can = |model: &str| all_can_answer(&["openai/m".into(), model.into()]);
        for model in ["opencode", "opencode:openai/m", "opencode@low"] {
            assert!(can(model).unwrap_err().starts_with("OpenCode can't answer"));
        }
        let why = can("antigravity:gemini-helium@low").unwrap_err();
        assert!(why.starts_with("Antigravity can't answer"), "{why}");
        // A server of skyarch's own agent may be called that.
        assert_eq!(can("opencode/m"), Ok(()));
        assert_eq!(can("pi:openai/m"), Ok(()));
        assert_eq!(harness("openrouter/a:free"), None);
    }

    #[test]
    fn a_harness_that_doesnt_answer_is_turned_off() {
        let of = |models: &[&str]| harnesses(models.iter().copied());
        assert_eq!(
            of(&["openai/m", "host/x"]),
            (
                vec![],
                vec!["claude-code", "codex", "pi", "opencode", "antigravity"]
            )
        );
        assert_eq!(
            of(&["claude-code:haiku@low", "openai/m"]),
            (
                vec!["claude-code"],
                vec!["codex", "pi", "opencode", "antigravity"]
            )
        );
        assert_eq!(
            of(&["codex", "claude-code", "pi:x/m"]).1,
            ["opencode", "antigravity"]
        );
        assert_eq!(turn_off(&[]), "");
        let script = turn_off(&["claude-code", "codex"]);
        assert!(script.starts_with(BUS));
        assert_eq!(script.matches("/release/skyarch agent off ").count(), 2);
        assert!(script.ends_with("/release/skyarch agent off codex"));
    }

    #[test]
    fn a_model_whose_tasks_are_done_is_not_looked_at() {
        let plan = plan();
        let runs = plan.runs();
        let all: Vec<_> = runs.iter().collect();
        assert_eq!(with_tasks_left(&plan, &all), plan.models);
        // The harness's are done: neither its sign-in nor its model matters to what is left.
        let left: Vec<_> = runs.iter().filter(|(m, _, _)| *m == "openai/m").collect();
        let models = with_tasks_left(&plan, &left);
        assert_eq!(models, ["openai/m"]);
        assert_eq!(harnesses(models.iter().copied()).0, Vec::<&str>::new());
    }

    #[test]
    fn a_run_keeps_its_caps_until_they_are_given_anew() {
        let given = |caps: &[(&str, &str)]| -> Caps {
            let owned = caps.iter().map(|(c, n)| ((*c).to_owned(), (*n).to_owned()));
            owned.collect()
        };
        let started = given(&[("--max-dollars", "5"), ("--max-limit", "30")]);
        let info = json!({ "caps": started });
        assert_eq!(caps(&info, Caps::new()), started);
        let more = caps(&info, given(&[("--max-dollars", "8")]));
        assert_eq!(
            more,
            given(&[("--max-dollars", "8"), ("--max-limit", "30")])
        );
        // A run from before they were written down.
        assert_eq!(caps(&json!({}), Caps::new()), Caps::new());
    }

    #[test]
    fn a_harness_of_the_persons_that_runs_refuses_the_run() {
        assert_eq!(alone_with_the_harnesses(&[]), Ok(()));
        let running = harnesses::Stranger {
            harness: ("claude-code", "Claude Code"),
            pid: 801,
            terminal: Some("pts/0".into()),
        };
        let why = alone_with_the_harnesses(&[running]).unwrap_err();
        assert!(why.contains("Claude Code (process 801 in the terminal pts/0)"));
        assert!(why.contains("quit it"), "{why}");
    }

    #[test]
    fn a_vm_that_isnt_back_is_told_whatever_became_of_the_run() {
        let failed = |why: &str| -> Result { Err(why.to_owned()) };
        assert_eq!(both(Ok(()), Ok(())), Ok(()));
        assert_eq!(both(failed("a"), Ok(())), failed("a"));
        assert_eq!(both(Ok(()), failed("b")), failed("b"));
        assert_eq!(both(failed("a"), failed("b")), failed("a\nb"));
    }

    #[test]
    fn the_desktop_is_told_in_words_the_shell_leaves_alone() {
        for text in [BEGUN, KEPT] {
            assert!(!text.contains(['\'', '\n', ';', '"']), "{text}");
            assert!(notice(text).contains(&format!("'fontsize:18 {text}'")));
        }
        assert!(BEGUN.contains("is undone"));
    }

    #[test]
    fn every_run_has_a_file_of_its_own_and_rounds_are_whole() {
        let plan = plan();
        let files: Vec<String> = plan
            .runs()
            .iter()
            .map(|(_, _, file)| file.display().to_string())
            .collect();
        assert_eq!(files[0], "claude-code_haiku@low/a.json");
        assert_eq!(files[3], "openai_m/b.json");
        assert_eq!(files[4], "claude-code_haiku@low/a.2.json");
        assert_eq!(files.len(), 8);
        let mut unique = files.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 8);
    }

    #[test]
    fn models_whose_results_would_mix_are_refused() {
        let apart = |models: &[&str]| {
            let models: Vec<String> = models.iter().map(|m| (*m).to_owned()).collect();
            apart(&models)
        };
        assert_eq!(apart(&["codex:m", "codex:m@low", "openai/m"]), Ok(()));
        let mixed = apart(&["x", "openrouter/a:free", "openrouter/a/free"]).unwrap_err();
        assert!(mixed.contains("openrouter/a:free and openrouter/a/free"));
        assert!(apart(&["codex:m", "codex_m"]).is_err());
        assert!(apart(&["m", "m"]).unwrap_err().contains("twice"));
    }

    #[test]
    fn a_run_says_what_it_consists_of() {
        let info = json!({ "models": ["claude-code:haiku@low", "openai/m"], "suite": "bench/tasks",
            "tasks": 2, "task_ids": ["a", "b"], "repeat": 2, "deployed": "abc1234" });
        assert_eq!(Plan::of(&info), Some(plan()));
        // One from before runs could be resumed.
        assert_eq!(Plan::of(&json!({ "models": ["m"], "tasks": 2 })), None);
    }

    #[test]
    fn only_a_whole_result_counts() {
        let dir = env::temp_dir().join(format!("xtask-bench-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.json");
        assert!(!has_result(&file));
        for (text, counts) in [
            ("", false),
            ("{\"ok\": tr", false),
            ("{\"ok\": false}", true),
            ("{\"ok\": false, \"void\": \"the limit\"}", false),
        ] {
            fs::write(&file, text).unwrap();
            assert_eq!(has_result(&file), counts, "{text}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_task_is_written_down_before_it_begins_and_when_it_ends() {
        let dir = env::temp_dir().join(format!("xtask-attempts-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut attempts = Attempts::open(&dir).unwrap();
        let first = attempts.begin("openai/m", "a").unwrap();
        let result = json!({ "spent": { "usd": 0.5 }, "model_turns": 2, "answer": "x" });
        attempts.end(first, &result).unwrap();
        attempts.begin("openai/m", "b").unwrap();
        // The host went down here, in the middle of a line.
        attempts.write(r#"{"n":2,"en"#).unwrap();
        let mut again = Attempts::open(&dir).unwrap();
        let third = again.begin("openai/m", "b").unwrap();
        again.end(third, &json!({ "ok": false })).unwrap();
        let text = fs::read_to_string(dir.join("attempts.jsonl")).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        let numbers: Vec<u64> = lines.iter().filter_map(|l| l["n"].as_u64()).collect();
        assert_eq!(numbers, [1, 1, 2, 3, 3]);
        assert_eq!(lines[1]["spent"]["usd"], 0.5);
        assert!(lines[1].get("answer").is_none());
        assert!(lines[4].get("spent").is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_harnesss_account_reads_from_busctl() {
        let limits = json!([{ "agent": "codex" },
            { "agent": "claude-code", "billing": "subscription", "read_at": 950 }]);
        let shown = json!({ "type": "s", "data": limits.to_string() });
        let start = started("claude-code", &format!("1000\n400\n{shown}\n")).unwrap();
        assert_eq!(
            (&start["at"], &start["signed_in_at"]),
            (&json!(1000), &json!(400))
        );
        // The host's clock, not the VM's.
        assert!(start["host_at"].as_u64().unwrap() > 1_700_000_000);
        assert_eq!(start["account"]["billing"], "subscription");
        // No file, and a reading of long ago.
        let old = started("claude-code", &format!("9000\n\n{shown}\n")).unwrap();
        assert_eq!(
            (&old["account"], &old["signed_in_at"]),
            (&Value::Null, &Value::Null)
        );
        assert!(started("codex", "1000\n400\nno property\n").is_err());
        // One of the limits is from long ago.
        let limits = json!([{ "agent": "codex", "billing": "subscription", "read_at": 8990,
            "limits": [{ "id": "a", "read_at": 8990 }, { "id": "b", "read_at": 100 }] }]);
        let shown = json!({ "type": "s", "data": limits.to_string() });
        let part = started("codex", &format!("9000\n400\n{shown}\n")).unwrap();
        assert_eq!(part["account"], Value::Null);
    }

    #[test]
    fn the_stamp_is_a_date_and_time() {
        let s = stamp();
        assert_eq!(s.len(), 15);
        assert!(s.starts_with("20"));
        assert_eq!(&s[8..9], "-");
    }
}
