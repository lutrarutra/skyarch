//! What the menu asks of the others: logind on the system's bus, systemd for the lock screen, the daemon.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use skyarch_hypr::Instance;
use skyarch_system::logind::{self, Manager, NotTurned, Turn};
use zbus::blocking::Connection;

use super::act::Act;
use super::losses::{self, Losses};
use crate::runs::Run;

/// How long the daemon may take to say whether the agent used the pointer.
const SAYS: Duration = Duration::from_secs(2);
/// How long to wait before the power button is asked for again.
const RETRY: Duration = Duration::from_secs(10);

/// The computer's power button opens the menu from now on, for as long as the shell runs: without it logind turns
/// the computer off at once. The key itself reaches Hyprland either way (`skyarch.lua`).
pub fn hold_power_key() {
    let hold = || {
        let mut said = false;
        loop {
            let why = "The power button opens skyarch's menu";
            let held = Manager::system().and_then(|l| l.inhibit("handle-power-key", why, false));
            match held {
                // logind watches it, and lets go when the shell ends.
                Ok(held) => return std::mem::forget(held),
                Err(e) if !said => {
                    eprintln!(
                        "skyarch-shell: the power button turns the computer off at once: {e}"
                    );
                    said = true;
                }
                Err(_) => {}
            }
            thread::sleep(RETRY);
        }
    };
    if let Err(e) = thread::Builder::new().name("power-key".into()).spawn(hold) {
        eprintln!("skyarch-shell: the power button turns the computer off at once: {e}");
    }
}

fn turn_of(act: Act) -> Option<Turn> {
    match act {
        Act::Sleep => Some(Turn::Suspend),
        Act::Restart => Some(Turn::Reboot),
        Act::ShutDown => Some(Turn::PowerOff),
        Act::Lock | Act::LogOut => None,
    }
}

/// What logind says isn't possible here. Where it says nothing all of it is offered, and the reason told once it
/// is chosen.
pub fn not_here() -> Vec<Act> {
    let Ok(logind) = Manager::system() else {
        return Vec::new();
    };
    let cannot = |act: &Act| turn_of(*act).is_some_and(|turn| logind.can(turn) == Ok(false));
    Act::ALL.into_iter().filter(cannot).collect()
}

/// What `act` breaks off now.
pub fn losses(act: Act, goals: &[String], browsers: &[String]) -> Result<Losses, String> {
    let logind = Manager::system().map_err(|e| e.to_string())?;
    Ok(losses::find(&logind, act, goals, browsers))
}

/// Why something wasn't done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// These keep the computer from it, by their own words.
    Blocked(Vec<String>),
    Because(String),
}

/// Does it. With `past_blocks` also where a program keeps the computer from it: polkit then asks for a password.
pub fn act(act: Act, past_blocks: bool) -> Result<(), Refused> {
    let because = |e: String| Refused::Because(e);
    let Some(turn) = turn_of(act) else {
        return match act {
            // As the shortcut does.
            Act::Lock => {
                let session = Connection::session().map_err(|e| because(e.to_string()))?;
                logind::restart_lock_screen(&session).map_err(|e| because(e.to_string()))
            }
            _ => {
                let left = Instance::find().and_then(|hyprland| hyprland.dispatch("hl.dsp.exit()"));
                left.map(drop).map_err(|e| because(e.to_string()))
            }
        };
    };
    let logind = Manager::system().map_err(|e| because(e.to_string()))?;
    logind.turn(turn, past_blocks).map_err(|not| match not {
        NotTurned::Blocked => {
            let blocks = logind.blocks().unwrap_or_default();
            let words = blocks.into_iter().map(|block| match block.why.trim() {
                "" => block.who,
                why => format!("{} ({why})", block.who),
            });
            Refused::Blocked(words.collect())
        }
        NotTurned::Failed(e) => because(e.to_string()),
    })
}

/// Asks a process to quit, as systemd does when the session ends.
pub fn quit(process: i64) {
    let pid = i32::try_from(process)
        .ok()
        .and_then(rustix::process::Pid::from_raw);
    let Some(pid) = pid else { return };
    if let Err(e) = rustix::process::kill_process(pid, rustix::process::Signal::TERM) {
        eprintln!("skyarch-shell: asking process {process} to quit: {e}");
    }
}

/// Whether the click just now was the user's: it may be the agent's own if that has used the pointer within the
/// last second. It can't without its daemon. One that doesn't answer isn't taken for a yes.
pub fn by_the_user() -> Result<(), String> {
    let session = Connection::session().map_err(|e| e.to_string())?;
    let Some((run, _)) = Run::now(&session) else {
        return Ok(());
    };
    let (sender, answer) = mpsc::channel();
    thread::spawn(move || {
        let said = run.call(&session, "PointedJustNow", &());
        let _ = sender.send(said.and_then(|said| said.body().deserialize::<bool>()));
    });
    match answer.recv_timeout(SAYS) {
        Ok(Ok(false)) => Ok(()),
        Ok(Ok(true)) => Err("The agent has just used the pointer itself: click again.".into()),
        Ok(Err(_)) | Err(_) => {
            Err("The agent doesn't say whether that click was its own: press Enter instead.".into())
        }
    }
}
