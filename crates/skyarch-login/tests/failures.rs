//! Every way the login screen can fail, on purpose: with shell scripts in the place of Hyprland, the greeter and the text login.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// A Hyprland that lives until it is told to end.
const LIVES: &str = "exec sleep 60";

struct Stage {
    folder: PathBuf,
}

impl Stage {
    fn new(name: &str) -> Stage {
        let folder =
            std::env::temp_dir().join(format!("skyarch-login-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        for inside in ["state", "run", "drm/card1-eDP-1", "drm/renderD128"] {
            fs::create_dir_all(folder.join(inside)).unwrap();
        }
        let stage = Stage { folder };
        stage.write("drm/card1-eDP-1/status", "connected\n");
        stage.write("kernel", "quiet splash\n");
        stage.write("config", "");
        stage.boot("first");
        stage.script("compositor", LIVES);
        stage.script("greeter", "echo shown; echo session; exec sleep 60");
        stage.script(
            "text",
            "echo \"$2\" > \"${0%/*}/why\"; echo $1 >> \"${0%/*}/texts\"",
        );
        stage
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.folder.join(name), text).unwrap();
    }

    fn boot(&self, id: &str) {
        self.write("boot", id);
    }

    fn script(&self, name: &str, text: &str) {
        let started = self.folder.join("started");
        let started = started.display();
        // A greeter draws nothing before its Hyprland is there. Without this it might be over before that one's first line.
        let wait = if name == "greeter" {
            format!("until grep -q \"^compositor .* $PPID$\" \"{started}\"; do sleep 0.01; done\n")
        } else {
            String::new()
        };
        self.write(
            name,
            &format!("#!/bin/sh\necho {name} $$ $PPID >> \"{started}\"\n{wait}{text}\n"),
        );
        let mode = fs::Permissions::from_mode(0o755);
        fs::set_permissions(self.folder.join(name), mode).unwrap();
    }

    fn start(&self) -> Child {
        let _ = fs::remove_file(self.folder.join("why"));
        let mut command = Command::new(env!("CARGO_BIN_EXE_skyarch-login"));
        for flag in [
            "state",
            "compositor",
            "config",
            "greeter",
            "text",
            "boot",
            "kernel",
            "vendor",
        ] {
            command.arg(format!("--{flag}")).arg(self.folder.join(flag));
        }
        command.arg("--screens").arg(self.folder.join("drm"));
        command.args([
            "--first-ms",
            "700",
            "--silence-ms",
            "500",
            "--settled-ms",
            "1500",
        ]);
        command.env("XDG_RUNTIME_DIR", self.folder.join("run"));
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command.spawn().unwrap()
    }

    /// Runs it to its end, and returns why there is a text login, if there is one.
    fn run(&self) -> Option<String> {
        let ended = end(&mut self.start());
        assert!(ended.success(), "{ended}");
        self.nothing_left();
        self.why()
    }

    fn why(&self) -> Option<String> {
        let why = fs::read_to_string(self.folder.join("why")).ok()?;
        Some(why.trim().to_owned())
    }

    /// How often `name` was started.
    fn count(&self, name: &str) -> usize {
        let started = fs::read_to_string(self.folder.join("started")).unwrap_or_default();
        started
            .lines()
            .filter(|line| line.starts_with(name))
            .count()
    }

    fn end_all(&self) {
        let started = fs::read_to_string(self.folder.join("started")).unwrap();
        for line in started.lines() {
            let id = line.split(' ').nth(1).unwrap();
            let _ = Command::new("kill")
                .args(["-9", id])
                .stderr(Stdio::null())
                .status();
            // Killed isn't gone yet: whoever inherited it has to notice.
            wait_for(|| !Path::new("/proc").join(id).exists());
        }
    }

    fn nothing_left(&self) {
        let started = fs::read_to_string(self.folder.join("started")).unwrap_or_default();
        for line in started.lines().filter(|line| !line.starts_with("text")) {
            let id = line.split(' ').nth(1).unwrap();
            assert!(!Path::new("/proc").join(id).exists(), "{line} still runs");
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn end(child: &mut Child) -> ExitStatus {
    let begun = Instant::now();
    loop {
        if let Some(ended) = child.try_wait().unwrap() {
            return ended;
        }
        if begun.elapsed() > Duration::from_secs(20) {
            child.kill().unwrap();
            panic!("it hangs");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for(what: impl Fn() -> bool) {
    let begun = Instant::now();
    while !what() {
        assert!(
            begun.elapsed() < Duration::from_secs(10),
            "it didn't happen"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_login_starts_the_session_and_no_text() {
    let stage = Stage::new("works");
    for _ in 0..3 {
        assert_eq!(stage.run(), None);
    }
    assert_eq!(stage.count("compositor"), 3);
}

/// VMware's graphics can't show what the greeter would draw with them, and Hyprland needs them.
#[test]
fn only_the_greeter_draws_in_software_and_only_in_vmware() {
    for (n, (vendor, expected)) in [("VMware, Inc.\n", "1"), ("QEMU\n", ""), ("", "")]
        .into_iter()
        .enumerate()
    {
        let stage = Stage::new(&format!("vendor-{n}"));
        stage.write("vendor", vendor);
        let says =
            |name: &str| format!("echo \"$LIBGL_ALWAYS_SOFTWARE\" > \"${{0%/*}}/{name}-gl\"");
        stage.script("compositor", &format!("{}; {LIVES}", says("compositor")));
        let shows = "sleep 0.1; echo shown; echo session; exec sleep 60";
        stage.script("greeter", &format!("{}; {shows}", says("greeter")));
        assert_eq!(stage.run(), None);
        let said = |name: &str| {
            let said = fs::read_to_string(stage.folder.join(format!("{name}-gl"))).unwrap();
            said.trim().to_owned()
        };
        assert_eq!(said("greeter"), expected, "{vendor}");
        assert_eq!(said("compositor"), "", "{vendor}");
    }
}

/// Each of them ends with the text login that says why, and not again in this start of the computer.
fn fails(name: &str, change: impl Fn(&Stage), words: &str) {
    let stage = Stage::new(name);
    change(&stage);
    let why = stage.run().expect("no text login");
    assert!(why.contains(words), "{why}");
    assert!(why.contains("computer starts next"), "{why}");
    let tries = stage.count("compositor");
    // Logged out of the text login's session, or greetd started anew.
    assert!(stage.run().is_some());
    assert_eq!(
        stage.count("compositor"),
        tries,
        "a second try in the same start"
    );
    // The next day, and the day after that.
    stage.boot("second");
    assert!(stage.run().unwrap().contains("sudo rm"));
    let tries = stage.count("compositor");
    for boot in ["third", "fourth"] {
        stage.boot(boot);
        assert!(stage.run().unwrap().contains("sudo rm"));
    }
    assert_eq!(stage.count("compositor"), tries, "it is tried for ever");
}

#[test]
fn hyprland_crashes() {
    let change = |s: &Stage| {
        s.script("compositor", "kill -KILL $$");
        s.script("greeter", "exec sleep 60");
    };
    fails("crash", change, "Hyprland ended");
}

#[test]
fn hyprland_crashes_later() {
    let change = |s: &Stage| {
        s.script("compositor", "sleep 0.3; kill -KILL $$");
        s.script("greeter", "echo shown; exec sleep 60");
    };
    fails("later", change, "Hyprland ended");
}

#[test]
fn hyprland_is_missing() {
    fails(
        "missing",
        |s| fs::remove_file(s.folder.join("compositor")).unwrap(),
        "can't be started",
    );
}

#[test]
fn hyprland_is_half_written() {
    fails(
        "half",
        |s| s.write("compositor", "\x7fELF"),
        "can't be started",
    );
}

#[test]
fn the_greeter_is_missing() {
    fails(
        "no-greeter",
        |s| fs::remove_file(s.folder.join("greeter")).unwrap(),
        "can't be started",
    );
}

#[test]
fn the_greeter_ends() {
    // As the loader does when a library is gone.
    fails(
        "greeter-ends",
        |s| s.script("greeter", "exit 127"),
        "login screen ended",
    );
}

#[test]
fn the_greeter_crashes_after_its_picture() {
    let change = |s: &Stage| s.script("greeter", "echo shown; echo alive; kill -KILL $$");
    fails("greeter-crash", change, "login screen ended");
}

#[test]
fn no_picture_comes() {
    fails(
        "dark",
        |s| s.script("greeter", "exec sleep 60"),
        "drew nothing",
    );
}

#[test]
fn it_hangs() {
    fails(
        "hang",
        |s| s.script("greeter", "echo shown; exec sleep 60"),
        "stopped answering",
    );
}

#[test]
fn both_ignore_that_they_should_end() {
    let change = |s: &Stage| {
        s.script("compositor", "trap '' TERM; while :; do sleep 0.1; done");
        s.script(
            "greeter",
            "trap '' TERM; echo shown; while :; do sleep 0.1; done",
        );
    };
    let stage = Stage::new("ignore");
    change(&stage);
    assert!(stage.run().unwrap().contains("stopped answering"));
}

#[test]
fn a_driver_that_comes_a_second_late_is_no_failure() {
    let stage = Stage::new("late");
    stage.script(
        "compositor",
        "[ -e \"${0%/*}/ready\" ] || { touch \"${0%/*}/ready\"; exit 1; }; exec sleep 60",
    );
    stage.script(
        "greeter",
        "echo shown; sleep 0.2; echo session; exec sleep 60",
    );
    assert_eq!(stage.run(), None);
    assert_eq!(stage.count("compositor"), 2);
}

#[test]
fn an_update_is_tried_again() {
    let stage = Stage::new("update");
    stage.script("greeter", "exit 1");
    for boot in ["first", "second", "third"] {
        stage.boot(boot);
        assert!(stage.run().is_some());
    }
    stage.script("greeter", "echo shown; echo session; exec sleep 60");
    stage.boot("fourth");
    assert_eq!(stage.run(), None);
}

#[test]
fn the_person_wants_text() {
    let stage = Stage::new("asked");
    stage.script("greeter", "echo shown; echo text; exec sleep 60");
    for _ in 0..3 {
        // Without a reason, and it isn't held against the login screen.
        assert_eq!(stage.run().as_deref(), Some(""));
    }
    assert_eq!(stage.count("compositor"), 3);
}

#[test]
fn the_kernels_command_line_wants_text() {
    let stage = Stage::new("kernel");
    stage.write("kernel", "quiet skyarch.login=text\n");
    assert_eq!(stage.run().as_deref(), Some(""));
    assert_eq!(stage.count("compositor"), 0);
}

#[test]
fn no_screen_is_connected() {
    let stage = Stage::new("no-screen");
    stage.write("drm/card1-eDP-1/status", "disconnected\n");
    assert_eq!(stage.run().as_deref(), Some(""));
    assert_eq!(stage.count("compositor"), 0);
}

#[test]
fn nothing_can_be_written() {
    let stage = Stage::new("read-only");
    fs::remove_dir(stage.folder.join("state")).unwrap();
    assert!(stage.run().unwrap().contains("can't write"));
    assert_eq!(stage.count("compositor"), 0);
}

#[test]
fn the_computer_shuts_down() {
    let stage = Stage::new("shutdown");
    stage.script(
        "greeter",
        "echo shown; while echo alive; do sleep 0.1; done",
    );
    for _ in 0..3 {
        // Counted before the start: on a busy computer the greeter is there before the next line is.
        let before = stage.count("greeter");
        let mut child = stage.start();
        wait_for(|| stage.count("greeter") > before);
        Command::new("kill")
            .arg(child.id().to_string())
            .status()
            .unwrap();
        assert!(end(&mut child).success());
        stage.nothing_left();
        assert_eq!(stage.why(), None);
    }
    // That was no failure.
    stage.script("greeter", "echo shown; echo session; exec sleep 60");
    assert_eq!(stage.run(), None);
}

/// They are asked to end before they are killed, and a computer that shuts down asks the text login.
#[test]
fn all_of_them_hear_that_they_should_end() {
    let stage = Stage::new("hears");
    let hears = "grep -E 'Sig(Blk|Ign)' /proc/self/status >> \"${0%/*}/signals\"";
    stage.script("compositor", &format!("{hears}; {LIVES}"));
    stage.script(
        "greeter",
        &format!("{hears}; sleep 0.2; echo shown; echo text; exec sleep 60"),
    );
    stage.script("text", &format!("{hears}; echo > \"${{0%/*}}/why\""));
    assert_eq!(stage.run().as_deref(), Some(""));
    let signals = fs::read_to_string(stage.folder.join("signals")).unwrap();
    let (mut masks, mut deaf) = (0, String::new());
    for line in signals.lines() {
        let (name, mask) = line.split_once(':').unwrap();
        // Bit by bit from the signal 1: SIGHUP, SIGINT and SIGTERM.
        let mask = u64::from_str_radix(mask.trim(), 16).unwrap();
        if mask & (1 | 1 << 1 | 1 << 14) != 0 {
            deaf.push_str(&format!("{name} {mask:x} "));
        }
        masks += 1;
    }
    assert_eq!((masks, deaf.as_str()), (6, ""));
}

#[test]
fn an_empty_battery_after_a_while_is_no_failure() {
    let stage = Stage::new("battery");
    stage.script(
        "greeter",
        "echo shown; while echo alive; do sleep 0.1; done",
    );
    let tries = || fs::read_to_string(stage.folder.join("state/tries")).unwrap_or_default();
    let mut child = stage.start();
    wait_for(|| tries().contains("trying"));
    wait_for(|| !tries().contains("trying"));
    child.kill().unwrap();
    child.wait().unwrap();
    stage.end_all();
    stage.script("greeter", "echo shown; echo session; exec sleep 60");
    stage.boot("second");
    assert_eq!(stage.run(), None);
}

#[test]
fn the_computer_stops_at_it() {
    let stage = Stage::new("stopped");
    stage.script(
        "greeter",
        "echo shown; while echo alive; do sleep 0.1; done",
    );
    let mut child = stage.start();
    wait_for(|| stage.count("greeter") > 0 && stage.count("compositor") > 0);
    // As with the power cut: nobody tidies up.
    child.kill().unwrap();
    child.wait().unwrap();
    stage.end_all();
    stage.boot("second");
    assert!(stage.run().unwrap().contains("stopped at it"));
    assert_eq!(stage.count("compositor"), 1);
}

#[test]
fn hyprland_isnt_given_greetds_socket() {
    let stage = Stage::new("socket");
    stage.script("compositor", "env > \"${0%/*}/env\"; exec sleep 60");
    stage.script(
        "greeter",
        "sleep 0.3; echo shown; echo session; exec sleep 60",
    );
    let mut command = stage.start();
    end(&mut command);
    let env = fs::read_to_string(stage.folder.join("env")).unwrap();
    assert!(!env.contains("GREETD_SOCK"), "{env}");
}

/// Hyprland has a key for a terminal then, which would be open to everybody before a login.
#[test]
fn hyprland_refuses_its_configuration() {
    let stage = Stage::new("refused");
    let hyprland = stage.folder.join("run/hypr/one");
    fs::create_dir_all(&hyprland).unwrap();
    let listener = UnixListener::bind(hyprland.join(".socket.sock")).unwrap();
    std::thread::spawn(move || {
        for answer in ["line 3: no\n", "\n"] {
            let mut stream = listener.accept().unwrap().0;
            let mut asked = [0; 64];
            let got = stream.read(&mut asked).unwrap();
            assert_eq!(&asked[..got], b"configerrors");
            stream.write_all(answer.as_bytes()).unwrap();
        }
    });
    assert!(stage.run().unwrap().contains("mistake"));
    stage.boot("second");
    assert_eq!(stage.run(), None);
}

/// greetd's own reader takes one thing on each line, and greetd ends where it can't read the file.
#[test]
fn greetd_can_read_its_configuration() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/greetd/skyarch.toml");
    for line in fs::read_to_string(file).unwrap().lines().map(str::trim) {
        let section = line.starts_with('[') && line.ends_with(']');
        let value = line.split_once('=').is_some_and(|(_, value)| {
            let value = value.trim();
            let quoted = value.len() > 1 && value.starts_with('"') && value.ends_with('"');
            (quoted && !value[1..value.len() - 1].contains('"')) || value.parse::<u32>().is_ok()
        });
        assert!(
            line.is_empty() || line.starts_with('#') || section || value,
            "{line}"
        );
    }
}

#[test]
fn after_the_first_account_comes_the_login_screen() {
    let stage = Stage::new("first");
    stage.script("greeter", "echo shown; echo login; exec sleep 60");
    // The script from its beginning: neither the text login nor a reason for it.
    assert_eq!(stage.run().as_deref(), Some(""));
    let texts = fs::read_to_string(stage.folder.join("texts")).unwrap();
    assert_eq!(texts, "\n");
    // And it is no failure.
    stage.script("greeter", "echo shown; echo session; exec sleep 60");
    assert_eq!(stage.run(), None);
}

/// What greetd runs, with its programs and the first start's socket in a folder.
#[test]
fn the_script_asks_for_the_first_account_while_it_is_waited_for() {
    let stage = Stage::new("script");
    let folder = stage.folder.display();
    let script = include_str!("../../../config/login/login")
        .replace("programs=/usr/lib/skyarch", &format!("programs={folder}"))
        .replace("/run/skyarch-first-start", &folder.to_string())
        .replace("/etc/greetd", &folder.to_string());
    stage.write("script", &script);
    for program in [
        "skyarch-login",
        "skyarch-first-start",
        "skyarch-first-startd",
    ] {
        let does = "[ \"$1\" = --check ] || echo \"${0##*/} $*\"";
        stage.script(program, does);
    }
    let run = |arguments: &[&str]| {
        let said = Command::new("sh")
            .arg(stage.folder.join("script"))
            .args(arguments)
            .output()
            .unwrap();
        String::from_utf8(said.stdout).unwrap().trim().to_owned()
    };
    assert_eq!(run(&[]), "skyarch-login");
    let socket = UnixListener::bind(stage.folder.join("socket")).unwrap();
    let window = format!("skyarch-login --greeter {folder}/skyarch-first-start");
    assert_eq!(run(&[]), window);
    // The text login has nobody to log in yet.
    stage.write("text-login", "");
    assert_eq!(run(&[]), window);
    assert_eq!(
        run(&["text", "It drew nothing."]),
        "skyarch-first-startd text It drew nothing."
    );
    fs::remove_file(stage.folder.join("skyarch-first-start")).unwrap();
    assert_eq!(run(&[]), "skyarch-first-startd text");
    drop(socket);
    fs::remove_file(stage.folder.join("socket")).unwrap();
    fs::remove_file(stage.folder.join("text-login")).unwrap();
    assert_eq!(run(&[]), "skyarch-login");
}
