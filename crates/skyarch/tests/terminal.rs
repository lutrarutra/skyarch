//! `skyarch terminal` as `skyarchd` uses it: in a terminal, here one the test holds, with the test as the daemon.

use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};
use skyarch_tools::terminal::{Develop, Ended, Looks, News, Order, Run, Stands, line, next};

struct Window {
    program: Child,
    keys: Option<File>,
    /// The thread that reads what is shown, and whether it is to end.
    reader: Option<thread::JoinHandle<()>>,
    closed: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<u8>>>,
    link: BufReader<UnixStream>,
    number: u32,
    folder: tempfile::TempDir,
}

impl Window {
    fn open() -> Window {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("socket");
        let listener = UnixListener::bind(&socket).unwrap();
        let master =
            openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let size = Winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        tcsetwinsize(&master, size).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let side = || {
            let mut options = File::options();
            options.read(true).write(true);
            options.open(name.to_str().unwrap()).unwrap()
        };
        let program = Command::new(env!("CARGO_BIN_EXE_skyarch"))
            .arg("terminal")
            .arg(&socket)
            .env("OPENAI_API_KEY", "a-key")
            .env("SKYARCH_THING", "skyarch's")
            // Nothing is made in the person's own.
            .env("HOME", folder.path())
            .env("XDG_RUNTIME_DIR", folder.path())
            // As in a window, also where the tests run without one.
            .env("TERM", "xterm-256color")
            .stdin(side())
            .stdout(side())
            .stderr(side())
            .spawn()
            .unwrap();
        let keys = File::from(master);
        let mut screen = keys.try_clone().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let reader = thread::spawn({
            let (seen, closed) = (seen.clone(), closed.clone());
            move || {
                let mut part = [0; 4096];
                let soon = Timespec {
                    tv_sec: 0,
                    tv_nsec: 20_000_000,
                };
                while !closed.load(Ordering::SeqCst) {
                    let mut ends = [PollFd::new(&screen, PollFlags::IN)];
                    if poll(&mut ends, Some(&soon)).unwrap() == 0 {
                        continue;
                    }
                    let Ok(count @ 1..) = screen.read(&mut part) else {
                        break;
                    };
                    seen.lock().unwrap().extend_from_slice(&part[..count]);
                }
            }
        });
        let link = BufReader::new(listener.accept().unwrap().0);
        Window {
            program,
            keys: Some(keys),
            reader: Some(reader),
            closed,
            seen,
            link,
            number: 0,
            folder,
        }
    }

    fn say(&mut self, order: &Order) {
        self.link
            .get_mut()
            .write_all(line(order).as_bytes())
            .unwrap();
    }

    fn start(&mut self, script: &str, looks: bool, seconds: u64) {
        self.number += 1;
        let folder = self.folder.path().display().to_string();
        let run = Run {
            terminal: 1,
            number: self.number,
            shown: script.into(),
            script: script.into(),
            folder: folder.clone(),
            folder_shown: "~/here".into(),
            note: String::new(),
            seconds,
            looks: looks.then_some(Looks {
                folder,
                system: false,
            }),
        };
        self.say(&Order::Run(run));
    }

    /// Until it ends: `goes` is told what comes before.
    fn end(&mut self, mut goes: impl FnMut(&mut Window, &str, bool)) -> Ended {
        loop {
            match next::<News>(&mut self.link).unwrap().expect("news") {
                News::Goes { last, password } => goes(self, &last, password),
                News::Ended(ended) => {
                    assert_eq!(ended.number, self.number);
                    return ended;
                }
                News::Stands(stands) => panic!("a command isn't an agent: {stands:?}"),
            }
        }
    }

    fn run(&mut self, script: &str) -> Ended {
        self.start(script, false, 60);
        self.end(|_, _, _| ())
    }

    fn look(&mut self, script: &str) -> Option<Ended> {
        self.start(script, true, 60);
        let ended = self.end(|_, _, _| ());
        // A kernel that can't hold it to that doesn't run it.
        if let Some(why) = &ended.failed {
            assert!(why.contains("Landlock"), "{why}");
            eprintln!("skipped: {why}");
            return None;
        }
        Some(ended)
    }

    fn seen(&self, what: &str) -> bool {
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            if String::from_utf8_lossy(&self.seen.lock().unwrap()).contains(what) {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// As a terminal's window does when it is closed.
    fn close(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        self.reader.take().unwrap().join().unwrap();
        self.keys = None;
    }

    fn type_in(&mut self, keys: &str) {
        let file = self.keys.as_mut().unwrap();
        file.write_all(keys.as_bytes()).unwrap();
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}

fn runs(pid: &str) -> bool {
    let stat = std::fs::read_to_string(Path::new("/proc").join(pid.trim()).join("stat"));
    stat.is_ok_and(|stat| !stat.contains(") Z "))
}

#[test]
fn a_command_is_seen_and_its_result_told() {
    let mut window = Window::open();
    let ended = window.run("echo out; echo err >&2; exit 3");
    assert_eq!((ended.code, ended.stopped), (Some(3), false));
    assert_eq!(ended.output, "out\r\nerr\r\n");
    assert!(window.seen("$ echo out; echo err >&2; exit 3"));
    assert!(window.seen("err\r\n") && window.seen("exit code 3"));
    // The next in the same window.
    let ended = window.run("pwd; tty; test -t 0 && test -t 1 && echo terminal; tput cols");
    assert_eq!(ended.code, Some(0));
    assert!(ended.output.contains("/dev/pts/") && ended.output.contains("terminal\r\n80"));
}

#[test]
fn a_command_gets_no_key_and_no_way_back() {
    let mut window = Window::open();
    let ended = window.run("env; ls -l /proc/self/fd | grep -c socket; echo .; cat /proc/$PPID/environ | tr '\\0' '\\n'");
    assert!(!ended.output.contains("a-key"), "{}", ended.output);
    assert!(!ended.output.contains("DISPLAY="), "{}", ended.output);
    assert!(ended.output.contains("\n0\r\n."), "{}", ended.output);
    assert!(ended.output.contains("Permission denied"));
}

#[test]
fn what_is_typed_goes_to_the_command() {
    let mut window = Window::open();
    window.start(
        "read -r name; read -rs word; echo \"[$name] ${#word}\"",
        false,
        60,
    );
    let mut named = false;
    let ended = window.end(|window, _, password| {
        if !std::mem::replace(&mut named, true) {
            window.type_in("Ann\r");
        }
        if password {
            window.type_in("hunter2\r");
        }
    });
    assert!(ended.output.ends_with("[Ann] 7\r\n"), "{:?}", ended.output);
    assert!(!ended.output.contains("hunter2"));
    assert!(!String::from_utf8_lossy(&window.seen.lock().unwrap()).contains("hunter2"));
}

#[test]
fn nothing_is_left_of_a_command_that_ended() {
    let mut window = Window::open();
    let ended = window
        .run("sleep 300 & echo $!; setsid -f sh -c 'echo $$ > left; exec sleep 300'; sleep 0.3");
    assert_eq!(ended.code, Some(0));
    let near = ended.output.lines().next().unwrap().to_owned();
    let far = std::fs::read_to_string(window.folder.path().join("left")).unwrap();
    assert!(!runs(&near) && !runs(&far));
}

#[test]
fn a_stop_and_the_time_limit_end_all_of_it() {
    let mut window = Window::open();
    window.start(
        "trap '' TERM INT HUP; echo $$; while :; do sleep 0.1; done",
        false,
        60,
    );
    let mut stopped = false;
    let ended = window.end(|window, _, _| {
        if !std::mem::replace(&mut stopped, true) {
            window.say(&Order::Stop);
        }
    });
    assert!(ended.stopped && !ended.too_long);
    assert!(!runs(ended.output.lines().next().unwrap()));
    window.start("echo begun; sleep 60", false, 1);
    let ended = window.end(|_, _, _| ());
    assert!(ended.too_long && !ended.stopped && ended.output.starts_with("begun"));
    // And the window goes on.
    assert_eq!(window.run("true").code, Some(0));
}

#[test]
fn closing_the_window_or_losing_the_daemon_ends_the_command() {
    for close in [true, false] {
        let mut window = Window::open();
        window.start(
            "trap '' HUP; echo $$ > pid; sleep 300; sleep 300",
            false,
            60,
        );
        let file = window.folder.path().join("pid");
        let until = Instant::now() + Duration::from_secs(5);
        let pid = loop {
            match std::fs::read_to_string(&file) {
                Ok(pid) if pid.ends_with('\n') => break pid,
                _ if Instant::now() > until => panic!("it didn't start"),
                _ => thread::sleep(Duration::from_millis(20)),
            }
        };
        if close {
            window.close();
        } else {
            window.link.get_ref().shutdown(Shutdown::Both).unwrap();
        }
        let until = Instant::now() + Duration::from_secs(8);
        while runs(&pid) {
            assert!(Instant::now() < until, "it still runs");
            thread::sleep(Duration::from_millis(50));
        }
        if close {
            // Nobody is told anything but that it has ended, or is gone.
            assert!(window.program.wait().unwrap().success());
        } else {
            assert!(window.seen("skyarch has stopped"));
        }
    }
}

#[test]
fn one_that_only_looks_can_only_look() {
    let mut window = Window::open();
    let folder = window.folder.path().to_owned();
    std::fs::write(folder.join("notes"), "words \x1b]52;c;aGk=\x07here\n").unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    let Some(ended) = window.look("cat notes") else {
        return;
    };
    assert_eq!(ended.code, Some(0));
    assert!(window.seen("words here\r\n"));
    assert!(!String::from_utf8_lossy(&window.seen.lock().unwrap()).contains("]52;"));
    let script = format!(
        "echo x > new; echo x > /tmp/skyarch-new; rm notes; cat {}; ls ~ /home; exec 3<>/dev/tcp/127.0.0.1/22; \
         kill -0 $PPID; cat /proc/$PPID/environ; echo $HOME; env | grep -c KEY",
        outside.path().display()
    );
    let ended = window.look(&script).unwrap();
    let denied =
        ended.output.matches("denied").count() + ended.output.matches("not permitted").count();
    assert!(denied >= 6, "{}", ended.output);
    assert!(folder.join("notes").exists() && !folder.join("new").exists());
    assert!(!Path::new("/tmp/skyarch-new").exists());
    assert!(
        ended.output.ends_with("/var/empty\r\n0\r\n"),
        "{}",
        ended.output
    );
}

#[test]
fn much_output_is_cut_and_said_so() {
    let mut window = Window::open();
    let ended = window.run("yes 0123456789 | head -c 300000; echo; echo end");
    assert!(ended.left_out > 200_000 && ended.output.ends_with("end\r\n"));
}

#[test]
fn the_window_stays_after_the_last_until_it_is_closed() {
    stays_until(|window| window.type_in("\r"));
    // By the daemon, as another request opens its own.
    stays_until(|window| window.say(&Order::Close));
}

fn stays_until(closes: impl Fn(&mut Window)) {
    let mut window = Window::open();
    window.run("echo hello");
    window.say(&Order::Over("The request is over".into()));
    assert!(window.seen("The request is over. Press Enter"));
    assert!(window.program.try_wait().unwrap().is_none());
    closes(&mut window);
    let until = Instant::now() + Duration::from_secs(5);
    while window.program.try_wait().unwrap().is_none() {
        assert!(Instant::now() < until, "it stays");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_terminal_that_was_done_takes_the_next_request_s_command() {
    let mut window = Window::open();
    window.run("echo hello");
    window.say(&Order::Over("The request is over".into()));
    assert!(window.seen("The request is over. Press Enter"));
    let ended = window.run("echo again");
    assert_eq!((ended.code, ended.output.trim()), (Some(0), "again"));
    window.say(&Order::Over("Over once more".into()));
    assert!(window.seen("Over once more. Press Enter"));
}

/// A developer agent that isn't one: it notes how it was started, and does what is typed.
const STAND_IN: &str = r#"#!/usr/bin/python3 -I
import json, os, subprocess, sys
here = os.path.dirname(os.path.abspath(sys.argv[0]))
with open(here + "/starts", "a") as notes:
    notes.write(json.dumps({"args": sys.argv[1:], "cwd": os.getcwd(), "env": dict(os.environ), "tty": os.isatty(0)}) + "\n")
if "--old" in open(here + "/how").read() and any(a.startswith("notify=") for a in sys.argv):
    sys.exit("error: unknown option")
notify = next((json.loads(a[7:]) for a in sys.argv if a.startswith("notify=")), None)
print("at work", flush=True)
for line in sys.stdin:
    if line.strip() == "finish":
        subprocess.run([*notify, '{"type":"agent-turn-complete"}'], check=True)
    if line.strip() == "leave":
        sys.exit(4)
    print("did " + line.strip(), flush=True)
"#;

impl Window {
    /// Has it start the stand-in in Codex's place, which is `how`; gives the folder with its notes.
    fn develop(&mut self, task: &str, how: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let bin = self.folder.path().join("bin");
        std::fs::create_dir_all(bin.join("project")).unwrap();
        std::fs::write(bin.join("how"), how).unwrap();
        let program = bin.join("codex");
        std::fs::write(&program, STAND_IN).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        self.say(&Order::Develop(Develop {
            agent: "codex".into(),
            name: "Codex".into(),
            program: program.display().to_string(),
            own: how == "--old",
            task: task.into(),
            folder: bin.join("project").display().to_string(),
            icons: how == "--icons",
        }));
        bin
    }

    fn stands(&mut self) -> Stands {
        match next::<News>(&mut self.link).unwrap().expect("news") {
            News::Stands(stands) => stands,
            other => panic!("{other:?}"),
        }
    }
}

fn starts(bin: &Path) -> Vec<serde_json::Value> {
    let notes = std::fs::read_to_string(bin.join("starts")).unwrap();
    notes
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn a_coding_agent_gets_its_task_and_says_how_it_stands() {
    let mut window = Window::open();
    // The person's own, which the way it is told by takes the place of.
    let codex = window.folder.path().join(".codex");
    let told = window.folder.path().join("told");
    std::fs::create_dir(&codex).unwrap();
    let notify = format!(
        "notify = [\"/usr/bin/python3\", \"-Ic\", \"import sys; open({told:?}, 'w').write(sys.argv[1])\"]\n"
    );
    std::fs::write(
        codex.join("config.toml"),
        notify.replace(&format!("{told:?}"), &format!("'{}'", told.display())),
    )
    .unwrap();
    let task = "make a page; $(touch /tmp/no) 'now'\nand well";
    let bin = window.develop(task, "");
    assert_eq!(window.stands(), Stands::Works);
    assert!(window.seen("at work"));
    let start = starts(&bin).remove(0);
    let args: Vec<_> = start["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    assert_eq!(args.last(), Some(&task));
    assert!(args.contains(&"check_for_update_on_startup=false"));
    assert!(
        args.iter()
            .any(|a| a.starts_with("notify=") && a.contains("--then"))
    );
    assert_eq!(start["tty"], true);
    assert!(start["cwd"].as_str().unwrap().ends_with("/bin/project"));
    // The person's environment, as in their terminal, and nothing of skyarch's.
    assert_eq!(start["env"]["OPENAI_API_KEY"], "a-key");
    assert!(start["env"].get("SKYARCH_THING").is_none());
    assert!(start["env"].get("SKYARCH_ICONS").is_none());
    window.type_in("finish\r");
    assert_eq!(window.stands(), Stands::Finished);
    assert!(window.seen("did finish"));
    let said = std::fs::read_to_string(&told).unwrap();
    assert!(said.contains("agent-turn-complete"), "{said}");
    // The daemon goes, and it goes on.
    window.link.get_ref().shutdown(Shutdown::Both).unwrap();
    thread::sleep(Duration::from_millis(300));
    window.type_in("more\r");
    assert!(window.seen("did more"));
    window.type_in("leave\r");
    assert!(window.seen("Codex has ended. Press Enter"));
    window.type_in("\r");
    assert!(window.program.wait().unwrap().success());
    let left = window.folder.path().join("skyarch/coding");
    assert_eq!(std::fs::read_dir(left).unwrap().count(), 0);
}

#[test]
fn an_older_agent_of_the_persons_starts_without_telling() {
    let mut window = Window::open();
    let bin = window.develop("a task", "--old");
    assert_eq!(window.stands(), Stands::Works);
    assert!(window.seen("at work"));
    let starts = starts(&bin);
    assert_eq!(
        (starts.len(), &starts[1]["args"]),
        (2, &serde_json::json!(["a task"]))
    );
    window.type_in("leave\r");
    let ended = loop {
        match next::<News>(&mut window.link).unwrap().expect("news") {
            News::Ended(ended) => break ended,
            other => assert_eq!(other, News::Stands(Stands::Works)),
        }
    };
    assert_eq!(ended.code, Some(4));
}

#[test]
fn one_that_draws_icons_may_use_the_command_for_it() {
    let mut window = Window::open();
    let bin = window.develop("like ink", "--icons");
    assert!(window.seen("at work"));
    assert_eq!(starts(&bin)[0]["env"]["SKYARCH_ICONS"], "1");
    window.type_in("leave\r");
}

#[test]
fn a_coding_agent_ends_with_its_window() {
    let mut window = Window::open();
    let bin = window.develop("a task", "");
    assert_eq!(window.stands(), Stands::Works);
    assert!(window.seen("at work"));
    let agent = || {
        let program = bin.join("codex").display().to_string();
        let all = std::fs::read_dir("/proc").unwrap().flatten();
        all.filter_map(|p| std::fs::read(p.path().join("cmdline")).ok())
            .any(|line| String::from_utf8_lossy(&line).contains(&program))
    };
    assert!(agent());
    window.close();
    let until = Instant::now() + Duration::from_secs(8);
    while agent() && Instant::now() < until {
        thread::sleep(Duration::from_millis(50));
    }
    assert!(!agent());
}
