//! Running a skill's tool: its own process, confined with Landlock before it starts.
//!
//! The process reads the system's programs and libraries, its skill's directory and what the tool
//! declares in `reads`, writes only what it declares in `writes`, connects only to the ports in
//! `net` (with DNS), and reaches no unix socket (the session bus included), no abstract socket
//! and no process outside its own. Permissions and dates of files aren't covered ([`skyarch_confine`]).
//! Children inherit all of it. It gets its parameters as one JSON
//! object on standard input; at most [`MAX_OUTPUT`] bytes of its output are read, and its process
//! group is killed at its time limit. See `docs/reports/landlock.md`.

use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use skyarch_confine::Confinement;

use crate::{DEFAULT_TIMEOUT, Error, Kind, Skill, Tool};

/// How often a running tool is looked at.
const POLL: Duration = Duration::from_millis(10);
/// How long past its time limit a tool's output is waited for, where something that left its
/// process group still holds it.
const LEFT_OPEN: Duration = Duration::from_secs(1);
/// The most bytes of a tool's output read; the rest is dropped.
pub const MAX_OUTPUT: usize = 8 * 1024;
/// The most bytes of its error output kept, for when it fails.
const MAX_ERRORS: usize = 1024;
/// The most memory a tool's process may map.
const MAX_MEMORY: u64 = 2 * 1024 * 1024 * 1024;

/// What a tool's run gave.
#[derive(Debug, Clone)]
pub struct Output {
    /// Its standard output, as text.
    pub text: String,
    /// Whether there was more than [`MAX_OUTPUT`].
    pub cut: bool,
    /// Its exit code; `None` when it was killed.
    pub code: Option<i32>,
    /// The end of its error output.
    pub errors: String,
    /// Whether it was stopped at its time limit.
    pub timed_out: bool,
    pub took: Duration,
}

impl Output {
    /// Whether it ran to the end and said it succeeded.
    pub fn succeeded(&self) -> bool {
        self.code == Some(0) && !self.timed_out
    }
}

/// Checks `args` against the tool's parameters: every one given, of its type, and nothing else.
pub fn check_args(tool: &Tool, args: &Map<String, Value>) -> Result<(), Error> {
    for (name, kind) in &tool.params {
        let value = args
            .get(name)
            .ok_or_else(|| Error(format!("{} needs {name}", tool.name)))?;
        let fits = match kind {
            Kind::String => value.is_string(),
            Kind::Number => value.is_number(),
            Kind::Boolean => value.is_boolean(),
        };
        if !fits {
            return Err(Error(format!("{name} must be a {kind:?}").to_lowercase()));
        }
    }
    if let Some(extra) = args.keys().find(|k| !tool.params.contains_key(*k)) {
        return Err(Error(format!("{} takes no {extra}", tool.name)));
    }
    Ok(())
}

/// The program and its arguments: an argument naming a file of the skill becomes its path.
fn command_line(skill: &Skill, tool: &Tool) -> Result<(PathBuf, Vec<PathBuf>), Error> {
    let (program, args) = tool
        .run
        .split_first()
        .ok_or_else(|| Error("the tool names no program".into()))?;
    let args = args
        .iter()
        .map(|arg| {
            let own = skill.dir.join(arg);
            if own.is_file() {
                own
            } else {
                PathBuf::from(arg)
            }
        })
        .collect();
    Ok((PathBuf::from(program), args))
}

fn home() -> Result<PathBuf, Error> {
    skyarch_files::home().ok_or_else(|| Error("no home directory".into()))
}

/// What `tool` may do: read and run the system's programs, read its skill, and what it declares.
fn confinement(skill: &Skill, tool: &Tool) -> Result<Confinement, Error> {
    let cannot = |e: skyarch_confine::Error| Error(format!("the tool can't be confined: {e}"));
    let mut confinement = Confinement::new()
        .and_then(|c| c.run("/usr"))
        .and_then(|c| c.read(&skill.dir))
        .map_err(cannot)?;
    let home = home()?;
    for (paths, write) in [(&tool.reads, false), (&tool.writes, true)] {
        for path in paths {
            let inside =
                crate::reachable(path, write).map_err(|e| Error(format!("{path}: {e}")))?;
            let path = home.join(inside);
            confinement = if write {
                confinement.write(path)
            } else {
                confinement.read(path)
            }
            .map_err(cannot)?;
        }
    }
    if !tool.net.is_empty() {
        confinement = confinement.connect(&tool.net).map_err(cannot)?;
    }
    Ok(confinement)
}

/// Reads at most `max` bytes from `from` in a thread, then drains the rest, so the program never
/// blocks on a full pipe.
fn collect(
    mut from: impl Read + Send + 'static,
    max: usize,
) -> std::thread::JoinHandle<(Vec<u8>, bool)> {
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut cut = false;
        let mut buf = [0u8; 4096];
        while let Ok(n) = from.read(&mut buf) {
            if n == 0 {
                break;
            }
            let room = max.saturating_sub(kept.len());
            kept.extend_from_slice(&buf[..n.min(room)]);
            cut |= n > room;
        }
        (kept, cut)
    })
}

/// Runs `tool` of `skill` with `args`, confined. Only skills without problems run. Once `stop` says
/// so, everything the tool started in its process group is killed and what it printed is dropped.
pub fn run(
    skill: &Skill,
    tool: &Tool,
    args: &Map<String, Value>,
    stop: &dyn Fn() -> bool,
) -> Result<Output, Error> {
    if let Some(problem) = skill.problems().into_iter().next() {
        return Err(Error(format!(
            "the skill {} can't run: {problem}",
            skill.id
        )));
    }
    check_args(tool, args)?;
    let (program, arguments) = command_line(skill, tool)?;
    let timeout = Duration::from_secs(tool.timeout.unwrap_or(DEFAULT_TIMEOUT).into());
    let confinement = confinement(skill, tool)?;
    let cpu = timeout.as_secs() + 1;
    let mut command = Command::new(&program);
    command
        .args(&arguments)
        .current_dir(&skill.dir)
        .env_clear()
        .env("HOME", home()?)
        .env("PATH", "/usr/bin")
        .env("LANG", "C.UTF-8")
        .env("SKYARCH_SKILL", &skill.id)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    // SAFETY: between fork and exec only async-signal-safe work happens: setrlimit and close_range are
    // system calls, and on failure the error is a plain OS error, which doesn't allocate.
    unsafe {
        command.pre_exec(move || {
            let limit = |resource, value: u64| {
                let limit = libc::rlimit {
                    rlim_cur: value,
                    rlim_max: value,
                };
                if libc::setrlimit(resource, &limit) == 0 {
                    Ok(())
                } else {
                    Err(std::io::Error::last_os_error())
                }
            };
            limit(libc::RLIMIT_CPU, cpu)?;
            limit(libc::RLIMIT_AS, MAX_MEMORY)?;
            limit(libc::RLIMIT_CORE, 0)?;
            // Nothing of the daemon's that isn't marked so, as what came over the bus. It is closed
            // when the tool starts, so the confinement below still has its own.
            let flags = libc::CLOSE_RANGE_CLOEXEC as libc::c_int;
            match libc::close_range(3, libc::c_uint::MAX, flags) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        });
    }
    confinement
        .on(&mut command)
        .map_err(|e| Error(format!("the tool can't be confined: {e}")))?;
    let started = Instant::now();
    let mut child = command
        .spawn()
        .map_err(|e| Error(format!("{}: {e}", program.display())))?;
    let group = child.id() as libc::pid_t;
    let kill_group = || {
        // SAFETY: a plain system call; the group is the child's own, made by `process_group(0)`.
        unsafe { libc::kill(-group, libc::SIGKILL) };
    };
    let output = collect(child.stdout.take().expect("piped"), MAX_OUTPUT);
    let errors = collect(child.stderr.take().expect("piped"), MAX_ERRORS * 4);
    if let Some(mut stdin) = child.stdin.take() {
        // A program that doesn't read its parameters closes the pipe, or leaves it full; that is
        // its business, and neither its time limit nor a stop waits for it.
        let args = Value::Object(args.clone()).to_string();
        std::thread::spawn(move || stdin.write_all(args.as_bytes()));
    }
    let stopped = || {
        kill_group();
        Error("stopped before it had finished".into())
    };
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() >= timeout => {
                timed_out = true;
                kill_group();
                break child.wait().ok();
            }
            Ok(None) if stop() => {
                let stopped = stopped();
                let _ = child.wait();
                return Err(stopped);
            }
            Ok(None) => std::thread::sleep(POLL),
            Err(_) => {
                kill_group();
                break child.wait().ok();
            }
        }
    };
    // Whatever it left running goes with it.
    kill_group();
    let took = started.elapsed();
    // A program that left the group may hold the output open still.
    while !(output.is_finished() && errors.is_finished()) {
        if stop() {
            return Err(stopped());
        }
        if started.elapsed() > timeout + LEFT_OPEN {
            return Err(Error(
                "it left a program running that keeps its output open".into(),
            ));
        }
        std::thread::sleep(POLL);
    }
    let (text, cut) = output.join().unwrap_or_default();
    let (errors, _) = errors.join().unwrap_or_default();
    let errors = String::from_utf8_lossy(&errors);
    let errors: String = {
        let chars: Vec<char> = errors.trim().chars().collect();
        chars[chars.len().saturating_sub(MAX_ERRORS)..]
            .iter()
            .collect()
    };
    Ok(Output {
        text: String::from_utf8_lossy(&text).into_owned(),
        cut,
        code: status.and_then(|s| s.code()),
        errors,
        timed_out,
        took,
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{Origin, SkillKind};

    fn tool(params: &str) -> Tool {
        let skill = Skill::parse(
            "t",
            SkillKind::System,
            Origin::User,
            Path::new("/nowhere"),
            &format!(
                "---\nname: T\ndescription: d\ntools:\n  - name: t\n    description: d\n    \
                 run: [/usr/bin/true]\n    params: {params}\n---\n"
            ),
        )
        .unwrap();
        skill.header.tools[0].clone()
    }

    #[test]
    fn parameters_are_checked() {
        let t = tool("{ folder: string, count: number }");
        let args = |v: Value| v.as_object().unwrap().clone();
        assert!(
            check_args(
                &t,
                &args(serde_json::json!({"folder": "Inbox", "count": 3}))
            )
            .is_ok()
        );
        let missing = check_args(&t, &args(serde_json::json!({"folder": "Inbox"}))).unwrap_err();
        assert_eq!(missing.0, "t needs count");
        let wrong =
            check_args(&t, &args(serde_json::json!({"folder": 1, "count": 3}))).unwrap_err();
        assert_eq!(wrong.0, "folder must be a string");
        let extra = check_args(
            &t,
            &args(serde_json::json!({"folder": "a", "count": 3, "rm": true})),
        )
        .unwrap_err();
        assert_eq!(extra.0, "t takes no rm");
    }

    /// A skill in a temporary directory with one tool running `script` through `/usr/bin/sh`.
    fn shell_skill(name: &str, script: &str, extra: &str) -> Skill {
        let dir = std::env::temp_dir().join(format!("skyarch-run-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tool.sh"), script).unwrap();
        let text = format!(
            "---\nname: Test\ndescription: d\ntools:\n  - name: t\n    description: d\n    \
             run: [/usr/bin/sh, tool.sh]\n{extra}---\n"
        );
        std::fs::write(dir.join("SKILL.md"), &text).unwrap();
        Skill::read(&dir, SkillKind::System, Origin::User).unwrap()
    }

    /// Runs a script confined; `None` where the kernel can't confine it (tools don't run there).
    fn confined(name: &str, script: &str, extra: &str) -> Option<Output> {
        ran(name, script, extra, &|| false).map(Result::unwrap)
    }

    /// The same, stopped once `stop` says so.
    fn ran(
        name: &str,
        script: &str,
        extra: &str,
        stop: &dyn Fn() -> bool,
    ) -> Option<Result<Output, Error>> {
        let skill = shell_skill(name, script, extra);
        let result = run(&skill, &skill.header.tools[0], &Map::new(), stop);
        std::fs::remove_dir_all(&skill.dir).unwrap();
        match result {
            Err(e) if e.0.contains("which this kernel lacks") => {
                eprintln!("skipped: {e}");
                None
            }
            other => Some(other),
        }
    }

    #[test]
    fn a_tool_reads_its_own_files_and_its_input() {
        let Some(out) = confined("own", "cat SKILL.md | head -1; cat; echo", "") else {
            return;
        };
        assert!(out.succeeded(), "{out:?}");
        assert_eq!(out.text, "---\n{}\n");
    }

    #[test]
    fn a_tool_reaches_nothing_else() {
        // Sockets and the network are in the spike's report; these are the files.
        let script = "cat /etc/hostname && echo hostname; ls ~ && echo home; \
                      echo x > out && echo wrote; echo x > /tmp/skyarch-run && echo tmp; exit 0";
        let Some(out) = confined("nothing", script, "") else {
            return;
        };
        assert!(out.succeeded(), "{out:?}");
        assert_eq!(out.text, "", "{out:?}");
        assert!(out.errors.contains("Permission denied"), "{out:?}");
    }

    #[test]
    fn a_tool_is_stopped_at_its_time_limit_and_its_output_is_capped() {
        let Some(out) = confined(
            "slow",
            "sleep 30 & yes | head -c 20000; sleep 30",
            "    timeout: 1\n",
        ) else {
            return;
        };
        assert!(out.timed_out, "{out:?}");
        assert!(out.took < Duration::from_secs(5), "{out:?}");
        assert!(out.cut);
        assert_eq!(out.text.len(), MAX_OUTPUT);
    }

    #[test]
    fn a_tool_is_stopped_with_all_it_started() {
        let started = Instant::now();
        let stop = || started.elapsed() > Duration::from_millis(300);
        // The second sleep holds the output open; the parameters are never read.
        let Some(out) = ran("stop", "sleep 31.25 & sleep 31.25", "", &stop) else {
            return;
        };
        assert!(out.unwrap_err().0.contains("stopped"));
        assert!(started.elapsed() < Duration::from_secs(5));
        let left = || {
            std::fs::read_dir("/proc").unwrap().flatten().any(|p| {
                std::fs::read(p.path().join("cmdline")).is_ok_and(|c| c == b"sleep\x0031.25\0")
            })
        };
        // Killed, and gone once its parent has seen it.
        while left() && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(POLL);
        }
        assert!(!left(), "a sleep is still running");
    }

    #[test]
    fn a_stop_doesnt_wait_for_what_left_the_group() {
        let started = Instant::now();
        let stop = || started.elapsed() > Duration::from_millis(300);
        let Some(out) = ran("left", "setsid sleep 3 & sleep 0.1", "", &stop) else {
            return;
        };
        assert!(out.is_err(), "{out:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_skill_with_problems_doesnt_run() {
        let skill = shell_skill("bad", "true", "    reads: [~/.ssh]\n");
        let e = run(&skill, &skill.header.tools[0], &Map::new(), &|| false).unwrap_err();
        std::fs::remove_dir_all(&skill.dir).unwrap();
        assert!(e.0.contains("private place"), "{e}");
    }
}
