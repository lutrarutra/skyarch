//! The service that installs and removes Arch's packages and upgrades the system: `skyarch-pkgd`, with root's
//! rights, started by the system bus when skyarch's daemon asks for something.
//!
//! What it takes and who may have what done is in `skyarch_packages`. Here is only what is linked
//! with libalpm: the worker, a process for each job (see `skyarch_packages::worker`).

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

use rustix::process::{Signal, geteuid, kill_current_process_group};
use skyarch_packages::config::{Config, PACMAN_CONF};
use skyarch_packages::gate::Gate;
use skyarch_packages::job::{Event, Failed, Job};
use skyarch_packages::removing::Around;
use skyarch_packages::{service, work, worker};

mod library;

/// Where the lists of packages are that plans are made with: the unit's `CacheDirectory`.
const LISTS: &str = "/var/cache/skyarch-pkgd";
/// The libalpm that the binding was made for: another one has other structures.
const LIBALPM: &str = "16.";

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !geteuid().is_root() || !(args.is_empty() || args == [worker::ARGUMENT]) {
        eprintln!("skyarch-pkgd is a service of the system, which skyarch starts when it needs it");
        return ExitCode::FAILURE;
    }
    if !alpm::version().starts_with(LIBALPM) {
        eprintln!(
            "skyarch-pkgd was made for libalpm {LIBALPM}x and not for {}: skyarch has to be built \
             anew",
            alpm::version()
        );
        return ExitCode::FAILURE;
    }
    let done = match args.is_empty() {
        true => service::serve(),
        false => be_worker().map_err(|e| e.to_string()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("skyarch-pkgd: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Does the one job that comes in, and tells what comes of it.
fn be_worker() -> io::Result<()> {
    // What the job starts, hooks and scripts too, gets neither end of the talk with the service.
    let input = File::from(rustix::io::fcntl_dupfd_cloexec(io::stdin(), 3)?);
    let output = File::from(rustix::io::fcntl_dupfd_cloexec(io::stdout(), 3)?);
    rustix::stdio::dup2_stdin(File::open("/dev/null")?)?;
    rustix::stdio::dup2_stdout(io::stderr())?;

    let mut input = BufReader::new(input);
    let mut line = String::new();
    input.read_line(&mut line)?;
    let job: Job = serde_json::from_str(&line)?;
    let gate = Arc::new(Gate::new(Box::new(output)));
    let guarded = gate.clone();
    thread::spawn(move || {
        // Nothing more comes: its end is the sign to stop.
        let _ = input.read_to_end(&mut Vec::new());
        if guarded.stop() {
            // With what fetches for it.
            let _ = kill_current_process_group(Signal::KILL);
        }
    });
    let done = Config::read(Path::new(PACMAN_CONF))
        .map_err(|e| Failed::new(format!("pacman's settings can't be used: {e}")))
        .and_then(|config| {
            let mut library = library::Library::new(config.clone(), gate.clone());
            let lists = Path::new(LISTS);
            work::work(&job, &config, lists, &mut library, &Around::here, &gate)
        });
    gate.tell(&match done {
        Ok(done) => Event::Done(done),
        Err(failed) => Event::Failed(failed),
    });
    Ok(())
}
