//! The person's VM while a run has it: one program at a time ([`Keep::lock`]), and a record on this
//! host of what was saved and whether it is back ([`Saved`]).
//!
//! Reverting the VM undoes whatever was done in it since its snapshot, and nothing brings that back.
//! So a snapshot is reverted to once: from then on, `--restore` only deletes what is left of the run.
//! And after a run that was cut short, the person may have gone on working in the VM, if only for a
//! minute: `--restore` always says what would be lost, and wants `--yes`, and `--lose-sign-in` beside it when
//! a sign-in may be lost. Only a run that ends itself
//! puts the VM back without asking, as it had it all the time. Not even that one does while a sign-in
//! isn't the one that was saved ([`Watch`]): then the VM as it is has the only good one.

use std::env;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;

use serde_json::{Value, json};

use super::harnesses::{self, SignIns};
use super::{SAVED, START, Vm, read_json};
use crate::{Result, install::KEPT_TIMES};

/// What a run saved of the VM.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Saved {
    /// The run's name.
    pub run: String,
    pub vmx: String,
    /// When, by this host's clock, and when the run last did something in the VM.
    pub at: i64,
    pub used_at: i64,
    pub sign_ins: SignIns,
    /// Surely nobody was signed in with a sign-in that is renewed. Without files alone it isn't sure: of a
    /// harness that the person turned off the daemon doesn't tell.
    pub nobody: bool,
    /// The harnesses the run turned off, without those that were off before.
    pub off: Vec<String>,
    /// It is being reverted to: noted before that begins. Found so later, the VM may be back.
    pub reverting: bool,
    /// The VM was reverted to it: it must not be again.
    pub back: bool,
}

impl Saved {
    fn of(value: &Value) -> Option<Saved> {
        let sign_ins = value["sign_ins"].as_object()?.iter();
        Some(Saved {
            run: value["run"].as_str()?.to_owned(),
            vmx: value["vmx"].as_str()?.to_owned(),
            at: value["at"].as_i64()?,
            used_at: value["used_at"].as_i64()?,
            sign_ins: sign_ins
                .map(|(harness, at)| Some((harness.clone(), at.as_i64()?)))
                .collect::<Option<_>>()?,
            // Not known from a record of before this was written down.
            nobody: value["nobody"].as_bool().unwrap_or(false),
            off: value["off"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|id| id.as_str().map(str::to_owned))
                .collect(),
            reverting: value["reverting"].as_bool().unwrap_or(false),
            back: value["back"].as_bool()?,
        })
    }

    fn json(&self) -> Value {
        json!({ "run": self.run, "vmx": self.vmx, "at": self.at, "used_at": self.used_at,
            "sign_ins": self.sign_ins, "nobody": self.nobody, "off": self.off, "reverting": self.reverting, "back": self.back })
    }

    /// What putting it back at `now` undoes, besides what the run did.
    fn undoes(&self, now: i64) -> String {
        if self.reverting {
            "the VM may be back already: putting it back was under way when that was cut short. Then all \
             that goes is what was done in it since"
                .to_owned()
        } else {
            format!(
                "whatever you did in the VM after the run, which last used it {} ago (signing in to \
                 an agent there, too)",
                time(now - self.used_at)
            )
        }
    }

    /// The sign-ins that putting it back may lose, by the VM's now: none when all are as they were.
    fn loses(&self, sign_ins: &Result<SignIns>) -> Vec<String> {
        match sign_ins {
            Ok(sign_ins) => harnesses::changed(&self.sign_ins, sign_ins)
                .into_iter()
                .map(|id| {
                    format!(
                        "{}'s sign-in isn't the one that was saved: if it was renewed, the saved one is \
                         used up, and you would have to sign in again",
                        harnesses::name(id)
                    )
                })
                .collect(),
            // The saved VM has no sign-in that could be used up.
            Err(_) if self.nobody && self.sign_ins.is_empty() => Vec::new(),
            Err(e) => vec![format!(
                "whether an agent's sign-in was renewed since can't be told: {e}. If one \
                 was, you would have to sign in again. If the VM is off, start it, and it can be told"
            )],
        }
    }
}

/// What the person has agreed to before the VM is put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agreed {
    /// Nothing yet: only what goes is said.
    Nothing,
    /// `--yes`: that what was done in it since goes.
    Yes,
    /// `--yes --lose-sign-in`: that a sign-in may go, too.
    LoseSignIn,
}

/// How to keep the VM as a run left it, instead of putting it back.
fn keeping(saved: Option<&Saved>) -> String {
    format!(
        "To keep the VM as it is now instead, delete its snapshots {SAVED} and {START} in VMware. {}",
        left_by_the_run(saved)
    )
}

/// What a run set in the VM, for whoever keeps it as the run left it.
fn left_by_the_run(saved: Option<&Saved>) -> String {
    let on = match saved {
        Some(saved) if saved.off.is_empty() => String::new(),
        Some(saved) => {
            let on: Vec<String> = saved
                .off
                .iter()
                .map(|id| format!("`skyarch agent on {id}`"))
                .collect();
            format!("\n- {}, which it turned off;", on.join(" and "))
        }
        None => {
            "\n- `skyarch agent on ID` for each agent it turned off (`skyarch agent list`);".into()
        }
    };
    format!(
        "It has the skyarch that was measured, and what the run set is to be set again in it, as far as \
         it had got:{on}\n- the agent and model you had chosen (`skyarch agent use`, or in skyarch's settings);\
         \n- how Firefox starts: take the run's lines `browser.startup.page` and \
         `browser.sessionstore.resume_from_crash` out of `user.js` in each Firefox profile, and reset both \
         in about:config. The tabs that were open before are gone;\
         \n- when the screen goes dark, locks and suspends, which is never now: \
         `mv {KEPT_TIMES} ~/.config/skyarch/idle.json`, if it is there, then \
         `systemctl --user restart skyarch-idle`."
    )
}

/// The sign-ins in the VM while a run has it. A revert over a renewed one would bring back the one
/// before, which is used up, so they are looked at right before each.
pub struct Watch {
    pub saved: Saved,
    /// The VM has run since the last look, or runs.
    pub up: bool,
    /// The result of the last task, or the note of the build: it is to tell the sign-ins after it.
    pub result: Option<PathBuf>,
    /// Why the VM must stay as it is, once that is known.
    stays: Option<String>,
}

impl Watch {
    pub fn new(saved: Saved, up: bool) -> Watch {
        Watch {
            saved,
            up,
            result: None,
            stays: None,
        }
    }

    /// Whether the VM may be reverted, by its `sign_ins` now; why not otherwise, which then stays so.
    pub fn may_revert(&mut self, sign_ins: impl FnOnce() -> Result<SignIns>) -> Result {
        if let Some(why) = &self.stays {
            return Err(why.clone());
        }
        // One that was off since the last look has the sign-ins it had.
        if !self.up {
            return Ok(());
        }
        let now = sign_ins();
        if let (Some(path), Ok(now)) = (self.result.take(), &now) {
            let noted = read_json(&path).and_then(|mut result| {
                result["sign_ins"] = json!(now);
                super::write_whole(&path, &result)
            });
            if let Err(e) = noted {
                eprintln!("xtask: the sign-ins after the task couldn't be noted: {e}");
            }
        }
        let had = &self.saved.sign_ins;
        let why = match now {
            Ok(now) => match harnesses::changed(had, &now).as_slice() {
                [] => return Ok(()),
                changed => {
                    let names: Vec<&str> = changed.iter().map(|id| harnesses::name(id)).collect();
                    format!(
                        "the sign-in of {} isn't the one that was saved. If it was renewed, the VM as it \
                         is has the only good one",
                        names.join(" and of ")
                    )
                }
            },
            // Nobody was signed in: there is nothing to lose.
            Err(_) if had.is_empty() => return Ok(()),
            Err(e) => format!(
                "whether a sign-in was renewed in the VM can't be told ({e}). If one was, the VM as it is \
                 has the only good one"
            ),
        };
        self.stays = Some(why.clone());
        Err(why)
    }

    /// The end of a run: puts the VM back, unless that would lose a sign-in. Then the VM, the snapshots
    /// and the record stay, and the error says what the person can do.
    pub fn finish(
        &mut self,
        vm: &Vm,
        keep: &Keep,
        sign_ins: impl FnOnce() -> Result<SignIns>,
    ) -> Result {
        if let Err(why) = self.may_revert(sign_ins) {
            return Err(format!(
                "the VM is NOT put back, and stays as the run left it: {why}.\nTo have it as it was before \
                 the run all the same: `cargo xtask bench --restore --yes --lose-sign-in`, and then sign in again in it.\n{}",
                keeping(Some(&self.saved))
            ));
        }
        give_back(vm, keep)
    }

    /// Whether the VM was found to have to stay as it is.
    pub fn stays(&self) -> bool {
        self.stays.is_some()
    }
}

/// Where this host keeps the record and the lock.
pub struct Keep {
    dir: PathBuf,
}

impl Keep {
    pub fn here() -> Result<Keep> {
        let state = env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".local/state")))
            .ok_or("neither XDG_STATE_HOME nor HOME is set")?;
        Ok(Keep::at(state.join("skyarch-xtask")))
    }

    fn at(dir: PathBuf) -> Keep {
        Keep { dir }
    }

    /// Takes the VM for this program, which does `what` with it, until the file given is dropped or
    /// the program ends, however it does.
    pub fn lock(&self, what: &str) -> Result<fs::File> {
        self.take(what, fs::File::try_lock)
    }

    /// The same beside others that do so too: they don't stand in each other's way, only in that of
    /// a program which has the VM to itself, and it in theirs.
    pub fn share(&self, what: &str) -> Result<fs::File> {
        self.take(what, fs::File::try_lock_shared)
    }

    fn take(
        &self,
        what: &str,
        lock: impl FnOnce(&fs::File) -> std::result::Result<(), fs::TryLockError>,
    ) -> Result<fs::File> {
        let path = self.dir.join("bench.lock");
        let failed = |e: std::io::Error| format!("{}: {e}", path.display());
        fs::create_dir_all(&self.dir).map_err(failed)?;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(failed)?;
        match lock(&file) {
            Ok(()) => {
                // For whoever is refused meanwhile.
                file.set_len(0)
                    .and_then(|()| file.write_all(what.as_bytes()))
                    .map_err(failed)?;
                Ok(file)
            }
            Err(fs::TryLockError::WouldBlock) => {
                let who = fs::read_to_string(&path).unwrap_or_default();
                Err(format!(
                    "{} has the VM, and another program would change it meanwhile: wait until that \
                     is done, or end it first",
                    if who.is_empty() { "a program" } else { &who }
                ))
            }
            Err(fs::TryLockError::Error(e)) => Err(failed(e)),
        }
    }

    /// Why the VM is to be put back first, if a run cut short has left that to do: what is changed in
    /// it until then is undone by it. Once it is back only snapshots are left, which is no reason.
    /// `snapshots`: those of the VM that was saved, if it is known, or of the one there is; None when
    /// they can't be told.
    pub fn waiting(
        &self,
        snapshots: impl FnOnce(Option<String>) -> Option<Vec<String>>,
    ) -> Option<String> {
        let saved = self.read();
        if saved.as_ref().is_some_and(|saved| saved.back) {
            return None;
        }
        let waits = match snapshots(saved.as_ref().map(|saved| saved.vmx.clone())) {
            Some(snapshots) => snapshots.iter().any(|s| s == SAVED),
            // A record that can't be read says no less.
            None => self.record().exists(),
        };
        if !waits {
            return None;
        }
        let run = saved
            .as_ref()
            .map_or("a run".to_owned(), |saved| format!("the run {}", saved.run));
        Some(format!(
            "{run} didn't finish, and the VM is still to be put back as it was before it, which \
             undoes what is changed in it now: `cargo xtask bench --restore` first.\n{}",
            keeping(saved.as_ref())
        ))
    }

    fn record(&self) -> PathBuf {
        self.dir.join("bench-vm.json")
    }

    /// What the last run saved, unless it was put back and cleaned up.
    pub fn read(&self) -> Option<Saved> {
        if !self.record().exists() {
            return None;
        }
        let saved = read_json(&self.record()).map(|value| Saved::of(&value));
        match saved {
            Ok(Some(saved)) => return Some(saved),
            Ok(None) => eprintln!("xtask: {} reads strangely", self.record().display()),
            Err(e) => eprintln!("xtask: {e}"),
        }
        None
    }

    /// Writes the record: whole or not at all, and on the disk before this returns.
    pub fn write(&self, saved: &Saved) -> Result {
        let new = self.dir.join("bench-vm.json.new");
        let write = || -> std::io::Result<()> {
            fs::create_dir_all(&self.dir)?;
            let mut file = fs::File::create(&new)?;
            file.write_all(format!("{}\n", saved.json()).as_bytes())?;
            file.sync_all()?;
            fs::rename(&new, self.record())?;
            fs::File::open(&self.dir)?.sync_all()
        };
        write().map_err(|e| format!("{}: {e}", self.record().display()))
    }

    pub fn clear(&self) -> Result {
        match fs::remove_file(self.record()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("{}: {e}", self.record().display()))
            }
            _ => Ok(()),
        }
    }
}

/// `cargo xtask bench --restore`: puts back the VM that a run cut short has left behind, at `now`.
/// Once it is back, only the snapshots are deleted, which undoes nothing. Before that it says what goes,
/// and does it only when that is `agreed` to: with a word of its own for a sign-in that changed since, or
/// that can't be compared, as nobody may have been told of that yet.
pub fn restore(
    vm: &Vm,
    keep: &Keep,
    agreed: Agreed,
    sign_ins: impl FnOnce() -> Result<SignIns>,
    now: i64,
) -> Result {
    let saved = keep.read();
    if let Some(saved) = saved.as_ref().filter(|saved| saved.vmx != vm.vmx) {
        return Err(another(saved));
    }
    if saved.as_ref().is_some_and(|saved| saved.back) {
        eprintln!("xtask: the VM is back already: deleting what is left of the run");
        // It may not have come up. One that runs isn't touched, and may only be listed by another
        // path, so that it can't be started is no reason to leave the snapshots.
        let started = if vm.runs() {
            Ok(())
        } else {
            vm.vmrun(&["start", &vm.vmx])
        };
        clean_up(vm, keep)?;
        return started.map_err(|e| {
            format!("the VM is back and its snapshots are deleted, but it may not run: {e}")
        });
    }
    let snapshots = vm.snapshots()?;
    let has = |name: &str| snapshots.iter().any(|s| s == name);
    if !has(SAVED) {
        // There is nothing to put back, and the VM stays as it is.
        clean_up(vm, keep)?;
        return if has(START) || saved.is_some() {
            eprintln!(
                "xtask: no snapshot {SAVED} to put back: the VM stays as it is, and the run's \
                 snapshots are gone. {}",
                left_by_the_run(saved.as_ref())
            );
            Ok(())
        } else {
            Err(format!("the VM has no snapshot {SAVED} to restore"))
        };
    }
    let (age, undoes, loses) = match &saved {
        Some(saved) => (
            format!(
                "it was saved {} ago, for the run {}",
                time(now - saved.at),
                saved.run
            ),
            saved.undoes(now),
            saved.loses(&sign_ins()),
        ),
        None => (
            "when it was saved isn't known".to_owned(),
            "whatever you did in the VM since: this host has no record of the run that saved it"
                .to_owned(),
            vec![
                "whether a sign-in was renewed since can't be told without that record. If one was, you \
                 would have to sign in again"
                    .to_owned(),
            ],
        ),
    };
    let (needed, words) = if loses.is_empty() {
        (Agreed::Yes, "--yes")
    } else {
        (Agreed::LoseSignIn, "--yes --lose-sign-in")
    };
    let undoes = format!(
        "putting the VM back undoes everything done in it since then ({age}). Besides what the run \
         did:\n- {}",
        [vec![undoes], loses].concat().join("\n- ")
    );
    if agreed != Agreed::LoseSignIn && agreed != needed {
        let still = if agreed == Agreed::Yes {
            "the VM is NOT put back: `--yes` alone doesn't give up a sign-in.\n"
        } else {
            ""
        };
        return Err(format!(
            "{still}{undoes}\n`cargo xtask bench --restore {words}` puts it back.\n{}",
            keeping(saved.as_ref())
        ));
    }
    eprintln!("xtask: {undoes}");
    give_back(vm, keep)
}

/// What to do when the record is of another VM.
pub fn another(saved: &Saved) -> String {
    format!(
        "the run {} has saved another VM, {}: `SKYARCH_VMX='{}' cargo xtask bench --restore` first",
        saved.run, saved.vmx, saved.vmx
    )
}

/// Puts the VM back as the run found it, and deletes the run's snapshots. It doesn't ask: that is for
/// [`restore`], and needless at the end of a run.
pub fn give_back(vm: &Vm, keep: &Keep) -> Result {
    if !vm.snapshots()?.iter().any(|s| s == SAVED) {
        return Err(format!("the VM has no snapshot {SAVED} to restore"));
    }
    eprintln!("xtask: restoring the VM ({SAVED})");
    let saved = keep.read();
    if let Some(saved) = &saved
        && let Err(e) = keep.write(&Saved {
            reverting: true,
            ..saved.clone()
        })
    {
        // Whoever restores later is asked all the same, only without this.
        eprintln!("xtask: that the VM is being put back couldn't be noted: {e}");
    }
    let _ = vm.vmrun(&["stop", &vm.vmx, "hard"]);
    vm.vmrun(&["revertToSnapshot", &vm.vmx, SAVED])
        .map_err(|e| {
            format!(
                "the VM couldn't be put back: {e}\n`cargo xtask bench --restore` tells what trying \
                 again undoes"
            )
        })?;
    // Before it runs: from here on what is done in it is the person's.
    let noted = keep.write(&Saved {
        back: true,
        vmx: vm.vmx.clone(),
        ..saved.unwrap_or_default()
    });
    let done = vm
        .vmrun(&["start", &vm.vmx])
        .and_then(|()| clean_up(vm, keep));
    match (done, noted) {
        (Ok(()), _) => Ok(()),
        (Err(e), Ok(())) => Err(format!(
            "the VM is back as it was, but not all is done: {e}\n`cargo xtask bench --restore` \
             does the rest, and doesn't revert it again"
        )),
        (Err(e), Err(unnoted)) => Err(format!(
            "the VM is back as it was, but not all is done: {e}\nDon't use `--restore --yes`, which would \
             revert it again, as that couldn't be noted ({unnoted}): start the VM and delete its \
             snapshots {SAVED} and {START} in VMware"
        )),
    }
}

/// Deletes the run's snapshots, and then the record. The VM isn't changed.
fn clean_up(vm: &Vm, keep: &Keep) -> Result {
    let snapshots = vm.snapshots()?;
    for name in [START, SAVED] {
        if snapshots.iter().any(|s| s == name) {
            vm.vmrun(&["deleteSnapshot", &vm.vmx, name])?;
        }
    }
    keep.clear()
}

/// A length of time for people, from seconds.
fn time(seconds: i64) -> String {
    match seconds {
        s if s < 0 => "an unknown time".into(),
        s if s < 90 * 60 => format!("{} min", s / 60),
        s if s < 48 * 3600 => format!("{:.1} h", s as f64 / 3600.0),
        s => format!("{} days", s / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::super::harnesses::tests::Home;
    use super::*;
    use std::sync::OnceLock;

    const NOW: i64 = 1_800_000_000;
    const HOUR: i64 = 3600;

    /// A `vmrun` for tests: the VM is a folder, with its snapshots in `snaps`, whether it runs in
    /// `on`, and all that was asked in `log`. A command fails while there is a file `no-COMMAND`.
    fn vmrun() -> &'static str {
        static STUB: OnceLock<String> = OnceLock::new();
        // One file for all tests, written by another process: a program that some other test starts just
        // then would inherit it open for writing, and until that runs nobody could start it ("Text file busy").
        STUB.get_or_init(|| {
            let path = env::temp_dir().join(format!("xtask-vmrun-{}", std::process::id()));
            let script = r#"#!/bin/sh
shift 2
command=$1 d=$(dirname "${2:-/nonexistent/x}")
case $command in list) echo "Total running VMs: 0"; exit 0 ;; esac
echo "$command${3:+ $3}" >> "$d/log"
if [ -e "$d/no-$command" ]; then echo "Error: no $command"; exit 1; fi
case $command in
  listSnapshots) echo "Total snapshots: 0"; cat "$d/snaps" ;;
  snapshot) echo "$3" >> "$d/snaps" ;;
  deleteSnapshot) grep -vx -- "$3" "$d/snaps" > "$d/left"; mv "$d/left" "$d/snaps" ;;
esac
exit 0
"#;
            let mut writes = std::process::Command::new("/bin/sh")
                .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
                .arg(&path)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut input = writes.stdin.take().unwrap();
            std::io::Write::write_all(&mut input, script.as_bytes()).unwrap();
            drop(input);
            assert!(writes.wait().unwrap().success());
            path.display().to_string()
        })
    }

    struct Lab {
        dir: PathBuf,
        vm: Vm,
        keep: Keep,
    }

    impl Lab {
        /// A VM with both snapshots, and the record of the run that made them.
        fn new(name: &str, saved: Option<Saved>) -> Lab {
            let dir = env::temp_dir().join(format!("xtask-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("snaps"), format!("mine\n{SAVED}\n{START}\n")).unwrap();
            let lab = Lab {
                vm: Vm {
                    vmrun: vmrun().to_owned(),
                    vmx: dir.join("a.vmx").display().to_string(),
                },
                keep: Keep::at(dir.clone()),
                dir,
            };
            if let Some(saved) = saved {
                let vmx = lab.vm.vmx.clone();
                lab.keep.write(&Saved { vmx, ..saved }).unwrap();
            }
            lab
        }

        fn restore(&self, yes: bool, sign_ins: Result<SignIns>) -> Result {
            self.agreed(if yes { Agreed::Yes } else { Agreed::Nothing }, sign_ins)
        }

        fn agreed(&self, agreed: Agreed, sign_ins: Result<SignIns>) -> Result {
            restore(&self.vm, &self.keep, agreed, || sign_ins, NOW)
        }

        fn fails(&self, command: &str, does: bool) {
            let file = self.dir.join(format!("no-{command}"));
            if does {
                fs::write(file, "").unwrap();
            } else {
                fs::remove_file(file).unwrap();
            }
        }

        /// What changed the VM since the last look.
        fn done(&self) -> Vec<String> {
            let log = fs::read_to_string(self.dir.join("log")).unwrap_or_default();
            let _ = fs::remove_file(self.dir.join("log"));
            let changes = log.lines().filter(|l| *l != "listSnapshots");
            changes.map(str::to_owned).collect()
        }

        fn snapshots(&self) -> String {
            fs::read_to_string(self.dir.join("snaps")).unwrap()
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn signed(at: i64) -> SignIns {
        [("claude-code".to_owned(), at)].into()
    }

    /// A run cut short a minute ago.
    fn cut() -> Saved {
        Saved {
            run: "r".into(),
            vmx: String::new(),
            at: NOW - 3 * HOUR,
            used_at: NOW - 60,
            sign_ins: signed(5),
            nobody: false,
            off: Vec::new(),
            reverting: false,
            back: false,
        }
    }

    const REVERTED: [&str; 5] = [
        "stop hard",
        "revertToSnapshot skyarch-bench-saved",
        "start",
        "deleteSnapshot skyarch-bench-start",
        "deleteSnapshot skyarch-bench-saved",
    ];

    #[test]
    fn a_run_cut_short_is_put_back() {
        let lab = Lab::new("cut", Some(cut()));
        lab.restore(true, Ok(signed(5))).unwrap();
        assert_eq!(lab.done(), REVERTED);
        assert_eq!(lab.snapshots(), "mine\n");
        assert_eq!(lab.keep.read(), None);
        assert!(lab.restore(true, Ok(signed(5))).is_err());
        assert!(lab.done().is_empty());
    }

    #[test]
    fn a_vm_that_is_back_is_never_reverted_again() {
        for fails in ["deleteSnapshot", "start"] {
            let lab = Lab::new(&format!("back-{fails}"), Some(cut()));
            lab.fails(fails, true);
            let why = give_back(&lab.vm, &lab.keep).unwrap_err();
            assert!(why.contains("back as it was"), "{why}");
            assert!(lab.done().contains(&REVERTED[1].to_owned()));
            // The person works on, for days, and signs in anew. Not even `--yes` reverts that.
            for yes in [false, true] {
                assert!(lab.restore(yes, Ok(signed(9))).is_err());
            }
            let mut done = lab.done();
            // A VM that can't be started has nothing left of the run all the same.
            assert_eq!(lab.keep.read().is_none(), fails == "start");
            if fails != "start" {
                lab.fails(fails, false);
                lab.restore(true, Ok(signed(9))).unwrap();
            }
            done.extend(lab.done());
            assert!(!done.iter().any(|d| d.contains("revert")), "{done:?}");
            assert!(!done.iter().any(|d| d.contains("stop")), "{done:?}");
            assert_eq!(lab.snapshots(), "mine\n");
            assert_eq!(lab.keep.read(), None);
        }
    }

    #[test]
    fn a_revert_that_failed_is_tried_again() {
        let lab = Lab::new("again", Some(cut()));
        lab.fails("revertToSnapshot", true);
        assert!(lab.restore(true, Ok(signed(5))).is_err());
        assert!(!lab.keep.read().unwrap().back);
        assert!(lab.snapshots().contains(SAVED));
        lab.fails("revertToSnapshot", false);
        lab.done();
        lab.restore(true, Ok(signed(5))).unwrap();
        assert_eq!(lab.done(), REVERTED);
    }

    #[test]
    fn a_vm_that_may_be_back_is_reverted_only_with_yes() {
        // The host went down after the revert and before that was noted: the note from before it is
        // there, and so are the snapshots.
        let lab = Lab::new("between", Some(cut()));
        lab.fails("revertToSnapshot", true);
        give_back(&lab.vm, &lab.keep).unwrap_err();
        lab.fails("revertToSnapshot", false);
        lab.done();
        let refused = lab.restore(false, Ok(signed(5))).unwrap_err();
        assert!(refused.contains("may be back already"), "{refused}");
        assert!(refused.contains("--yes"), "{refused}");
        assert!(lab.done().is_empty());
        lab.restore(true, Ok(signed(5))).unwrap();
        assert_eq!(lab.done(), REVERTED);
    }

    #[test]
    fn the_end_of_a_run_puts_the_vm_back_without_asking() {
        let lab = Lab::new("end", Some(cut()));
        give_back(&lab.vm, &lab.keep).unwrap();
        assert_eq!(lab.done(), REVERTED);
        assert_eq!(lab.keep.read(), None);
    }

    #[test]
    fn what_may_be_the_persons_is_told_and_undone_only_with_yes() {
        let long_ago = Saved {
            used_at: NOW - 2 * HOUR,
            ..cut()
        };
        let clock_set_back = Saved {
            used_at: NOW + HOUR,
            ..cut()
        };
        let cases = [
            // However short a time ago.
            ("just-now", Some(cut()), Ok(signed(5)), "used it 1 min ago"),
            ("worked", Some(long_ago), Ok(signed(5)), "2.0 h ago"),
            ("clock", Some(clock_set_back), Ok(signed(5)), "unknown time"),
            (
                "renewed",
                Some(cut()),
                Ok(signed(6)),
                "Claude Code's sign-in",
            ),
            (
                "signed-out",
                Some(cut()),
                Ok(SignIns::new()),
                "Claude Code's sign-in",
            ),
            (
                "off",
                Some(cut()),
                Err("the VM doesn't answer".into()),
                "can't be told",
            ),
            ("unknown", None, Ok(signed(5)), "no record"),
        ];
        for (name, saved, sign_ins, why) in cases {
            let known = saved.is_some();
            // The word for a sign-in is asked for only when one is at stake.
            let same = known && sign_ins == Ok(signed(5));
            let lab = Lab::new(name, saved);
            let refused = lab.restore(false, sign_ins.clone()).unwrap_err();
            assert!(refused.contains(why), "{name}: {refused}");
            assert!(refused.contains("--yes"), "{name}: {refused}");
            assert!(!known || refused.contains("saved 3.0 h ago"), "{refused}");
            assert!(lab.done().is_empty(), "{name}");
            assert_eq!(lab.keep.read().is_some(), known, "{name}");
            assert_eq!(refused.contains("--lose-sign-in"), !same, "{refused}");
            if same {
                lab.restore(true, sign_ins).unwrap();
            } else {
                let refused = lab.restore(true, sign_ins.clone()).unwrap_err();
                assert!(refused.contains("NOT put back"), "{name}: {refused}");
                assert!(refused.contains(why), "{name}: {refused}");
                assert!(lab.done().is_empty(), "{name}");
                assert!(lab.snapshots().contains(SAVED), "{name}");
                lab.agreed(Agreed::LoseSignIn, sign_ins).unwrap();
            }
            assert_eq!(lab.done(), REVERTED, "{name}");
        }
    }

    #[test]
    fn a_vm_that_is_off_needs_no_word_for_a_sign_in_nobody_had() {
        let off = || Err("the VM doesn't answer".into());
        let nobody = Saved {
            sign_ins: SignIns::new(),
            nobody: true,
            ..cut()
        };
        let lab = Lab::new("nobody", Some(nobody.clone()));
        let told = lab.restore(false, off()).unwrap_err();
        assert!(told.contains("--restore --yes`"), "{told}");
        assert!(told.contains("signing in to"), "{told}");
        lab.restore(true, off()).unwrap();
        assert_eq!(lab.done(), REVERTED);
        // Someone signed in since, as is seen; or the record doesn't settle it: one harness couldn't be
        // told, or the record is from before that was written down.
        let unsure = Saved {
            nobody: false,
            ..nobody.clone()
        };
        for (saved, now) in [(nobody, Ok(signed(9))), (unsure, off())] {
            let lab = Lab::new("somebody", Some(saved));
            let refused = lab.restore(true, now).unwrap_err();
            assert!(refused.contains("--lose-sign-in"), "{refused}");
            assert!(lab.done().is_empty());
        }
        let mut old = cut().json();
        old.as_object_mut().unwrap().remove("nobody");
        assert!(!Saved::of(&old).unwrap().nobody);
    }

    #[test]
    fn only_the_vm_that_was_saved_is_put_back() {
        let lab = Lab::new("other", Some(cut()));
        let mut other = lab.keep.read().unwrap();
        other.vmx = "/vms/b.vmx".into();
        lab.keep.write(&other).unwrap();
        let refused = lab.restore(true, Ok(signed(5))).unwrap_err();
        assert!(refused.contains("/vms/b.vmx"), "{refused}");
        assert!(lab.done().is_empty());
    }

    #[test]
    fn without_the_saved_vm_nothing_is_reverted() {
        let lab = Lab::new("gone", Some(cut()));
        fs::write(lab.dir.join("snaps"), format!("{START}\n")).unwrap();
        lab.restore(false, Ok(signed(5))).unwrap();
        assert_eq!(lab.done(), [REVERTED[3]]);
        assert_eq!(lab.keep.read(), None);
        // The person deleted both.
        let lab = Lab::new("kept", Some(cut()));
        fs::write(lab.dir.join("snaps"), "mine\n").unwrap();
        lab.restore(false, Ok(signed(5))).unwrap();
        assert!(lab.done().is_empty());
        assert_eq!(lab.keep.read(), None);
    }

    #[test]
    fn one_program_at_a_time_has_the_vm() {
        let lab = Lab::new("lock", Some(cut()));
        let held = lab.keep.lock("a long benchmark").unwrap();
        let refused = lab.keep.lock("a deploy").unwrap_err();
        assert!(
            refused.starts_with("a long benchmark has the VM"),
            "{refused}"
        );
        drop(held);
        // A program that another test starts has its files, this one too, until it runs.
        let free = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            lab.keep.lock("a deploy").is_ok()
        });
        assert!(free);
        // The next one refused is told of the last to have it.
        let _held = (0..100).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            lab.keep.lock("a run").ok()
        });
        let refused = lab.keep.lock("a deploy").unwrap_err();
        assert!(refused.starts_with("a run has the VM"), "{refused}");
    }

    #[test]
    fn programs_that_share_the_vm_keep_out_the_one_that_wants_it_alone() {
        let lab = Lab::new("share", None);
        let one = lab.keep.share("a command").unwrap();
        let _two = lab.keep.share("a command").unwrap();
        drop(one);
        let refused = lab.keep.lock("a run").unwrap_err();
        assert!(refused.starts_with("a command has the VM"), "{refused}");
        let other = Lab::new("alone", None);
        let _held = other.keep.lock("a run").unwrap();
        let refused = other.keep.share("a command").unwrap_err();
        assert!(refused.starts_with("a run has the VM"), "{refused}");
    }

    #[test]
    fn a_vm_still_to_be_put_back_is_waiting() {
        let lab = Lab::new("waiting", Some(cut()));
        let waiting = |names: &[&str]| {
            let names = names.iter().map(|n| (*n).to_owned()).collect();
            lab.keep.waiting(|_| Some(names))
        };
        assert!(waiting(&["mine", SAVED]).unwrap().contains("the run r"));
        // Without VMware to ask, the record tells.
        let asked = |vmx: Option<String>| {
            assert_eq!(vmx, Some(lab.vm.vmx.clone()));
            None
        };
        assert!(lab.keep.waiting(asked).unwrap().contains("the run r"));
        // The person kept the VM as it is, and deleted the snapshot.
        assert_eq!(waiting(&["mine", START]), None);
        // Back, with snapshots left over: nothing more is undone.
        let saved = lab.keep.read().unwrap();
        let back = Saved {
            back: true,
            ..saved
        };
        lab.keep.write(&back).unwrap();
        assert_eq!(waiting(&[SAVED, START]), None);
        // A record cut off, and none at all.
        fs::write(lab.keep.record(), "{").unwrap();
        assert!(lab.keep.waiting(|_| None).is_some());
        lab.keep.clear().unwrap();
        assert!(waiting(&["mine", SAVED]).is_some());
        assert_eq!(waiting(&["mine"]), None);
        assert_eq!(lab.keep.waiting(|_| None), None);
    }

    #[test]
    fn a_vm_with_a_renewed_sign_in_is_not_reverted() {
        // The stand-in for Claude Code runs after the VM was saved: in a terminal, say.
        let home = Home::new("watch");
        home.sign_in("2 hours ago");
        let now = || harnesses::sign_ins(home.shell());
        let saved = Saved {
            sign_ins: now().unwrap(),
            off: vec!["codex".into()],
            ..cut()
        };
        let lab = Lab::new("watch", Some(saved.clone()));
        let result = lab.dir.join("a.json");
        fs::write(&result, r#"{"ok":true}"#).unwrap();
        let mut watch = Watch::new(saved, true);
        watch.result = Some(result.clone());
        assert_eq!(watch.may_revert(now), Ok(()));
        let before = read_json(&result).unwrap();
        assert_eq!(before["sign_ins"], json!(watch.saved.sign_ins));
        home.run_claude();
        watch.result = Some(result.clone());
        let why = watch.may_revert(now).unwrap_err();
        assert!(why.contains("Claude Code isn't the one"), "{why}");
        // The result tells it, for the report and for whoever goes on with the run.
        let after = read_json(&result).unwrap();
        assert_ne!(after["sign_ins"], before["sign_ins"]);
        assert_eq!(after["ok"], true);
        // The end of the run leaves everything, whatever a later look would say.
        let kept = watch.finish(&lab.vm, &lab.keep, || panic!("it is known"));
        let kept = kept.unwrap_err();
        for says in [
            "NOT put back",
            "--restore --yes --lose-sign-in",
            "sign in again",
            SAVED,
            "`skyarch agent on codex`",
            "browser.startup.page",
            KEPT_TIMES,
        ] {
            assert!(kept.contains(says), "{says}: {kept}");
        }
        assert!(lab.done().is_empty());
        assert!(lab.snapshots().contains(SAVED));
        assert!(!lab.keep.read().unwrap().reverting);
        // Only when the person asks for it.
        assert!(lab.restore(false, now()).is_err());
        assert!(lab.done().is_empty());
        assert!(lab.restore(true, now()).is_err());
        assert!(lab.done().is_empty());
        lab.agreed(Agreed::LoseSignIn, now()).unwrap();
        assert_eq!(lab.done(), REVERTED);
    }

    #[test]
    fn a_vm_whose_sign_ins_cant_be_looked_at_is_not_reverted() {
        let lab = Lab::new("unseen", Some(cut()));
        let silent = || Err("the VM doesn't answer".into());
        let mut watch = Watch::new(cut(), true);
        let kept = watch.finish(&lab.vm, &lab.keep, silent).unwrap_err();
        assert!(kept.contains("can't be told"), "{kept}");
        assert!(lab.done().is_empty());
        // Off since the last look: nothing can have changed.
        let mut watch = Watch::new(cut(), false);
        assert_eq!(watch.may_revert(|| panic!("the VM is off")), Ok(()));
        // Nobody was signed in: a VM that hangs is put back.
        let nobody = Saved {
            sign_ins: SignIns::new(),
            ..cut()
        };
        let mut watch = Watch::new(nobody.clone(), true);
        watch.finish(&lab.vm, &lab.keep, silent).unwrap();
        assert_eq!(lab.done(), REVERTED);
        // Someone signed in meanwhile.
        let mut watch = Watch::new(nobody, true);
        assert!(watch.may_revert(|| Ok(signed(9))).is_err());
        assert!(watch.stays.is_some());
    }

    #[test]
    fn keeping_the_vm_names_what_the_run_turned_off() {
        assert!(!keeping(Some(&cut())).contains("agent on"));
        let off = Saved {
            off: vec!["claude-code".into(), "codex".into()],
            ..cut()
        };
        let both = "`skyarch agent on claude-code` and `skyarch agent on codex`";
        assert!(keeping(Some(&off)).contains(both));
        assert!(keeping(None).contains("skyarch agent list"));
        // Written down for whoever is told later.
        let lab = Lab::new("off-ones", Some(off));
        let told = lab.keep.waiting(|_| None).unwrap();
        assert!(told.contains(both), "{told}");
        assert!(
            lab.restore(false, Ok(signed(5)))
                .unwrap_err()
                .contains(both)
        );
    }
}
