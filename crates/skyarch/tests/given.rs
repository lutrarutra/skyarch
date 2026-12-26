//! What a developer agent really gets as it is started from the card: its whole command line, its environment and every
//! file it is pointed at, for each agent, with skills of all three kinds there. The agents are a script here that writes
//! that down.
//!
//! What the MCP server answers it is in skyarchd's own tests (`mcp`).

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};
use skyarch_skills::{Origin, Root, SkillKind, State, find_in};

const SKYARCH: &str = env!("CARGO_BIN_EXE_skyarch");
/// Each agent's ID, its program, whether it is handed a copy of the skills rather than finding them by their links, and
/// whether it can be given the desktop.
const AGENTS: [(&str, &str, bool, bool); 5] = [
    ("claude-code", "claude", true, true),
    ("codex", "codex", false, true),
    ("pi", "pi", false, true),
    ("opencode", "opencode", false, true),
    ("antigravity", "agy", true, false),
];
/// Said in the name, the text, a file and a program of a skill of each kind.
const MARKS: [(SkillKind, &str); 3] = [
    (SkillKind::System, "zebrasystem"),
    (SkillKind::Developer, "zebradeveloper"),
    (SkillKind::Workflow, "zebraworkflow"),
];
/// One that is off.
const OFF: &str = "zebraoff";

/// The script: its words, its environment, and all that lies in the runtime folder and where it works.
const AGENT: &str = r#"#!/bin/sh
{
  for word in "$@"; do printf 'word %s\n' "$word"; done
  env | sed 's/^/env /'
  for folder in "$XDG_RUNTIME_DIR" "$PWD" "$HOME"; do
    find -L "$folder" -type f ! -path '*/.config/skyarch/*' ! -path '*/bin/*' ! -name 'told*' \
      -exec printf 'file %s\n' {} \; -exec cat {} \;
  done
} > "$HOME/told.new"
mv "$HOME/told.new" "$HOME/told"
"#;

/// The script that writes the skill it is asked for, as the guide in its folder says: the kind is where it is.
const WRITER: &str = r#"#!/bin/sh
grep -q "^You are in .*$(basename "$PWD")" .agents/skills/*/SKILL.md || exit 3
mkdir -p .fresh/scripts
printf '#!/bin/sh\necho hello\n' > .fresh/scripts/hello.sh
chmod +x .fresh/scripts/hello.sh
case "$PWD" in
  */developer-skills) more= ;;
  *) more='triggers: [fresh start]
tools:
  - name: hello
    description: Says hello.
    run: [/usr/bin/sh, scripts/hello.sh]
    read_only: true
' ;;
esac
printf -- '---\nname: fresh\ndescription: d\n%s---\n1. Go.\n' "$more" > .fresh/SKILL.md
mv .fresh fresh
printf '%s\n' "$@" > "$HOME/told"
"#;

/// A session bus of its own, with the daemon's part in it: it gives the start for a word.
struct Bus {
    daemon: Child,
    address: String,
}

impl Bus {
    fn start() -> Option<Bus> {
        let daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut daemon) = daemon else {
            let needed = std::env::var_os("CI").is_some();
            assert!(!needed, "this test needs dbus-daemon");
            eprintln!("skipped: there is no dbus-daemon here");
            return None;
        };
        let mut address = String::new();
        let said = daemon.stdout.take().unwrap();
        BufReader::new(said).read_line(&mut address).unwrap();
        let address = address.trim().to_owned();
        Some(Bus { daemon, address })
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

struct Agents1 {
    start: String,
}

#[zbus::interface(name = "ai.skyarch.Agents1")]
impl Agents1 {
    fn take_desktop(&self, _word: &str) -> String {
        self.start.clone()
    }
}

struct Home(tempfile::TempDir);

impl Home {
    /// A home with a skill of each kind, all on, one that is off, and the agents.
    fn new() -> Home {
        let home = Home(tempfile::tempdir().unwrap());
        for folder in ["bin", "run/skyarch", "work"] {
            fs::create_dir_all(home.at(folder)).unwrap();
        }
        for (_, program, ..) in AGENTS {
            runs(&home.at("bin").join(program), AGENT);
        }
        let config = home.at(".config/skyarch");
        let write = |kind: SkillKind, mark: &str| {
            let skill = config.join(kind.folder()).join(mark);
            fs::create_dir_all(skill.join("scripts")).unwrap();
            let text =
                format!("---\nname: {mark}\ndescription: {mark} is meant\n---\nDo {mark}.\n");
            fs::write(skill.join("SKILL.md"), text).unwrap();
            runs(
                &skill.join("scripts/run.sh"),
                &format!("#!/bin/sh\necho {mark}\n"),
            );
        };
        MARKS.iter().for_each(|(kind, mark)| write(*kind, mark));
        let roots = SkillKind::ALL.map(|kind| Root {
            kind,
            origin: Origin::User,
            path: config.join(kind.folder()),
        });
        let mut state = State::default();
        for skill in find_in(&roots).skills {
            state.turn_on(&skill.id, skill.hash().unwrap());
        }
        write(SkillKind::Developer, OFF);
        let state = serde_json::to_string(&state).unwrap();
        fs::write(config.join("skills.json"), state).unwrap();
        home
    }

    fn at(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
    }

    /// What `agent` was given when it was started as `start` says, on `bus`.
    fn started(&self, start: &Value, bus: Option<&str>) -> String {
        let task = self.at("handed.json");
        fs::write(&task, start.to_string()).unwrap();
        let _ = fs::remove_file(self.at("told"));
        let path = format!("{}:/usr/bin:/bin", self.at("bin").display());
        let done = Command::new(SKYARCH)
            .args(["agent", "begin"])
            .arg(&task)
            .env_clear()
            .env("HOME", self.0.path())
            .env("XDG_CONFIG_HOME", self.at(".config"))
            .env("XDG_RUNTIME_DIR", self.at("run"))
            .env("PATH", path)
            .env("DBUS_SESSION_BUS_ADDRESS", bus.unwrap_or("unix:path=/none"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
        fs::read_to_string(self.at("told")).unwrap()
    }
}

fn runs(at: &Path, text: &str) {
    fs::write(at, text).unwrap();
    fs::set_permissions(at, fs::Permissions::from_mode(0o755)).unwrap();
}

/// What was told, without what each start has anew.
fn marks(told: &str) -> Vec<&'static str> {
    let all = MARKS.iter().map(|(_, mark)| *mark).chain([OFF]);
    all.filter(|mark| told.contains(mark)).collect()
}

#[test]
fn a_developer_agent_gets_the_developer_skills_that_are_on_and_no_other() {
    let home = Home::new();
    let bus = Bus::start();
    for (agent, _, takes_copy, takes_desktop) in AGENTS {
        // What one that could use the desktop was pointed at lies there still; the next isn't told of it.
        let _ = fs::remove_file(home.at("run/skyarch/pi-desktop.js"));
        let start =
            json!({ "agent": agent, "own": true, "folder": home.at("work"), "task": "fix it" });
        let told = home.started(&start, None);
        let expected = ["zebradeveloper"];
        assert_eq!(marks(&told), expected, "{agent}: {told}");
        assert!(told.contains("fix it"), "{agent}: {told}");
        // The binary's own folder is the only place that could have the name.
        assert!(!told.contains("skyarch"), "{agent}: {told}");
        assert!(!told.contains("mcp"), "{agent}: {told}");
        assert!(told.contains("scripts/run.sh"), "with its program: {told}");
        // One way or the other, so that none has them twice by skyarch.
        assert_eq!(told.contains("run/developer-skills/"), takes_copy, "{told}");
        let links = fs::read_dir(home.at(".agents/skills")).unwrap();
        let links: Vec<_> = links.map(|entry| entry.unwrap().path()).collect();
        assert_eq!(links, [home.at(".agents/skills/zebradeveloper")]);
        let to = home.at(".config/skyarch/developer-skills/zebradeveloper");
        assert_eq!(fs::read_link(&links[0]).unwrap(), to);

        let Some(bus) = bus.as_ref().filter(|_| takes_desktop) else {
            continue;
        };
        // As skyarchd answers for the switch.
        let daemon = Agents1 {
            start: start.to_string(),
        };
        let _daemon = zbus::blocking::connection::Builder::address(bus.address.as_str())
            .unwrap()
            .name("ai.skyarch.Agent1")
            .unwrap()
            .serve_at("/ai/skyarch/Agents1", daemon)
            .unwrap()
            .build()
            .unwrap();
        let mut start = start.clone();
        start["desktop"] = json!("a word");
        let told = home.started(&start, Some(&bus.address));
        // The system skills come by the server that it is given, and by nothing else.
        assert_eq!(marks(&told), expected, "{agent}: {told}");
        assert!(told.contains("mcp"), "{agent}: {told}");
    }
}

#[test]
fn with_no_developer_skill_on_nothing_is_added() {
    let home = Home::new();
    fs::remove_file(home.at(".config/skyarch/skills.json")).unwrap();
    for (agent, ..) in AGENTS {
        let start =
            json!({ "agent": agent, "own": true, "folder": home.at("work"), "task": "fix it" });
        let told = home.started(&start, None);
        assert_eq!(marks(&told), [""; 0], "{agent}: {told}");
        let words: Vec<&str> = told.lines().filter(|l| l.starts_with("word ")).collect();
        let expected: &[&str] = match agent {
            "pi" => &["word --", "word fix it"],
            "opencode" => &["word --prompt", "word fix it"],
            "antigravity" => &["word --prompt-interactive", "word fix it"],
            _ => &["word fix it"],
        };
        assert_eq!(words, expected, "{agent}");
        assert!(!told.contains("OPENCODE_CONFIG_CONTENT"), "{told}");
        assert!(!home.at("run/developer-skills").exists());
        assert!(!home.at(".agents").exists());
    }
}

#[test]
fn one_of_each_kind_is_written_where_it_belongs_and_is_off() {
    for kind in SkillKind::ALL {
        let home = Home::new();
        runs(&home.at("bin/claude"), WRITER);
        let folder = home.at(".config/skyarch").join(kind.folder());
        let start = json!({
            "agent": "claude-code",
            "own": true,
            "folder": folder,
            "aim": { "skill": kind },
            "task": "say hello",
        });
        let told = home.started(&start, None);
        // Only the guide for that kind, and of the person's own neither names nor texts. What it is handed as one of
        // its own is those that are on, which are the developer skills.
        assert!(
            told.contains("say hello") && told.contains("Use the skill write-"),
            "{told}"
        );
        let first = told
            .lines()
            .find(|line| line.starts_with("Use the skill"))
            .unwrap();
        assert_eq!(marks(first), [""; 0], "{first}");
        assert!(first.contains(&kind.title().to_lowercase()), "{first}");

        let ask = |words: &[&str]| {
            let done = Command::new(SKYARCH)
                .args(words)
                .env("HOME", home.0.path())
                .env("XDG_CONFIG_HOME", home.at(".config"))
                .output()
                .unwrap();
            String::from_utf8(done.stdout).unwrap()
        };
        let listed = ask(&["skills"]);
        let line = listed
            .lines()
            .find(|line| line.starts_with("fresh "))
            .unwrap();
        let words: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(words[1..4], [&kind.to_string(), "yours", "off"], "{listed}");
        let at = folder.join("fresh");
        assert_eq!(
            ask(&["skills", "check", at.to_str().unwrap()]),
            "fresh: fine\n"
        );
    }
}

#[test]
fn one_that_is_to_be_changed_is_named_and_no_other() {
    let home = Home::new();
    let start = json!({
        "agent": "pi",
        "own": true,
        "folder": home.at(".config/skyarch/workflows"),
        "aim": { "skill": "workflow" },
        "skill": "zebraworkflow",
        "task": "shorter",
    });
    let told = home.started(&start, None);
    let first = told
        .lines()
        .find(|line| line.contains("Use the skill"))
        .unwrap();
    assert_eq!(marks(first), ["zebraworkflow"], "{first}");
}
