//! That skyarch's Claude Code and Codex and those the user installed for their own work know nothing of
//! each other: with stand-ins for all four, in a home of the test's own.
//!
//! A stand-in keeps its sign-in where the real program does, by the same variables, and notes each start.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use skyarch_models::agents::Agent;
use skyarch_models::own::Passing;
use skyarch_models::{claude_code, codex};

use super::{ChatChoice, Driver, Session, home_with, probe, program, read_limits, sign_out};

/// In every setting of the user's that must not reach skyarch's.
const THEIRS: &str = "the-users-own";

/// What the user's environment has for their own.
const SET: [&str; 10] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "CODEX_API_KEY",
    "AWS_PROFILE",
    "NODE_OPTIONS",
];

/// A stand-in for either program, which notes its starts in `notes`.
fn stand_in(program: &Path, notes: &Path) {
    let script = r#"#!/bin/sh
notes='NOTES'
{ echo "start $(basename "$0") $*"; echo "folder $(pwd)"; env; cat "$HOME"/.agents/skills/*/*; } >> "$notes" 2>/dev/null
case $(basename "$0") in
claude) file=${CLAUDE_CONFIG_DIR:-$HOME/.claude}/.credentials.json;;
codex) file=${CODEX_HOME:-$HOME/.codex}/auth.json;;
esac
case "$1 $2" in
"auth login"|"login -c") echo "signed in" > "$file";;
"auth logout"|"logout -c") rm -f "$file";;
"auth status") if [ -e "$file" ]; then echo '{"loggedIn": true}'; else echo '{"loggedIn": false}'; fi;;
"login status") [ -e "$file" ] || { echo "Not logged in" >&2; exit 1; };;
"-p --input-format"|"app-server -c") read -r _;;
*) echo "not known here: $*" >> "$notes"; exit 2;;
esac
"#;
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    let script = script.replace("NOTES", notes.to_str().unwrap());
    fs::write(program, script).unwrap();
    fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
}

/// All in `dir` but what is in `skyarchs`: what it holds and when it was changed.
fn all_in(dir: &Path, skyarchs: &[PathBuf], found: &mut BTreeMap<PathBuf, String>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if skyarchs.contains(&path) {
            continue;
        }
        let is = path.symlink_metadata().unwrap();
        let holds = if is.is_dir() {
            all_in(&path, skyarchs, found);
            // Its time changes with skyarch's folders in it.
            format!("{:o}", is.permissions().mode())
        } else if is.is_symlink() {
            format!("{:?}", fs::read_link(&path).unwrap())
        } else {
            let (mode, at) = (is.permissions().mode(), is.modified().unwrap());
            format!("{mode:o} {at:?} {:?}", fs::read(&path).unwrap())
        };
        found.insert(path, holds);
    }
}

#[test]
fn the_users_own_and_skyarchs_know_nothing_of_each_other() {
    const NAME: &str = "harness::apart::the_users_own_and_skyarchs_know_nothing_of_each_other";
    let as_the_user = |home: &Path, command: &mut Command| {
        for name in SET {
            command.env(name, THEIRS);
        }
        command
            .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
            .env("CODEX_HOME", home.join(".codex"))
            .env("XDG_RUNTIME_DIR", home.join("run"))
            .env("PATH", format!("{}/.local/bin:/usr/bin", home.display()));
    };
    let Some(home) = home_with(NAME, as_the_user) else {
        return;
    };
    let (their_starts, our_starts) = (home.join("run/theirs"), home.join("run/ours"));
    fs::create_dir_all(home.join("run")).unwrap();

    // The user's, installed and signed in to as their makers do it.
    for (path, holds) in [
        (".claude.json", "{}"),
        (".claude/.credentials.json", "their sign-in"),
        (".claude/settings.json", "{}"),
        (".claude/CLAUDE.md", "their words"),
        (".claude/projects/-home-u/1.jsonl", "their chat"),
        (".codex/auth.json", "their sign-in"),
        (".codex/config.toml", "model = 'theirs'"),
        (".codex/sessions/1.jsonl", "their chat"),
        (".agents/skills/theirs/SKILL.md", "their skill"),
        (
            ".config/skyarch/developer-skills/review/SKILL.md",
            "a zebradeveloper",
        ),
    ] {
        fs::create_dir_all(home.join(path).parent().unwrap()).unwrap();
        fs::write(home.join(path), holds).unwrap();
    }
    // A developer skill that is on, as `skyarch_skills::links` has it.
    std::os::unix::fs::symlink(
        home.join(".config/skyarch/developer-skills/review"),
        home.join(".agents/skills/review"),
    )
    .unwrap();
    let version = home.join(".local/share/claude/versions/2.9.9/claude");
    stand_in(&version, &their_starts);
    stand_in(&home.join(".local/bin/codex"), &their_starts);
    std::os::unix::fs::symlink(&version, home.join(".local/bin/claude")).unwrap();
    let skyarchs = [
        home.join("run"),
        home.join(".local/share/skyarch"),
        home.join(".local/state/skyarch"),
        home.join(".config/skyarch"),
    ];
    let theirs = || {
        let mut found = BTreeMap::new();
        all_in(&home, &skyarchs, &mut found);
        // Made on the way to skyarch's.
        found.retain(|path, _| !skyarchs.iter().any(|s| s.starts_with(path)));
        found
    };
    let before = theirs();
    assert!(before.len() > 10);

    let agents = ["claude-code", "codex"].map(|id| Agent::find(id).unwrap());
    let [claude, codex] = agents;
    // Theirs doesn't pass for skyarch's.
    for agent in agents {
        assert_eq!(agent.installed(), None);
        assert!(program(agent).unwrap_err().contains("its own copy"));
        assert!(read_limits(agent).is_err());
    }
    let known = |id: &str| agents.iter().any(|agent| agent.id == id);
    assert!(
        !probe::all()
            .iter()
            .any(|info| known(&info.id) && info.installed)
    );

    // Nor their sign-in for a sign-in of skyarch's.
    for agent in agents {
        stand_in(&agent.own_copy().unwrap().1.unwrap(), &our_starts);
        assert!(program(agent).unwrap().starts_with(&skyarchs[1]));
    }
    let signed_out = |agent: &'static Agent| match agent.id {
        "claude-code" => super::claude::signed_out(agent, &|| false),
        _ => super::codex::signed_out(agent, &|| false),
    };
    for agent in agents {
        assert_eq!(signed_out(agent), Some(true), "{}", agent.id);
    }

    // Everything skyarch starts them for.
    let run = |command: skyarch_models::Result<Command>| {
        assert!(command.unwrap().status().unwrap().success());
    };
    let passing = Passing::new("test").unwrap();
    run(claude_code::Places::user().unwrap().sign_in(&passing, None));
    run(codex::Places::user()
        .unwrap()
        .sign_in(&passing, None, false));
    for agent in agents {
        assert_eq!(signed_out(agent), Some(false), "{}", agent.id);
        // It says nothing, which isn't what this is about.
        let _ = read_limits(agent);
    }
    let _ = probe::all();
    let skyarch = Path::new("/usr/bin/skyarch");
    for agent in agents {
        let (command, driver): (Command, Box<dyn Driver>) = if agent.id == claude.id {
            let (command, driver) = super::claude::start(skyarch, None, None, None).unwrap();
            (command, Box::new(driver))
        } else {
            let (command, driver) = super::codex::start(skyarch, None, None, None).unwrap();
            (command, Box::new(driver))
        };
        let choice = ChatChoice {
            agent,
            model: None,
            effort: None,
        };
        let starts = || {
            let noted = fs::read_to_string(&our_starts).unwrap();
            noted.lines().filter(|l| l.starts_with("start ")).count()
        };
        let had = starts();
        let _session = Session::spawn(&choice, command, driver, None).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while starts() == had {
            assert!(Instant::now() < until, "{}", agent.id);
            thread::sleep(Duration::from_millis(5));
        }
    }
    sign_out(claude, claude_code::ACCOUNT).unwrap();
    assert_eq!(signed_out(claude), Some(true));
    assert_eq!(signed_out(codex), Some(false));
    sign_out(codex, codex::ACCOUNT).unwrap();
    assert_eq!(signed_out(codex), Some(true));

    // Nothing of theirs was started or changed, and nothing of theirs got in.
    assert!(!their_starts.exists());
    assert_eq!(theirs(), before);
    let noted = fs::read_to_string(&our_starts).unwrap();
    assert!(!noted.contains(THEIRS), "{noted}");
    assert!(
        !noted.contains("their skill") && !noted.contains("zebradeveloper"),
        "{noted}"
    );
    assert!(!noted.contains("not known here"), "{noted}");
    for line in noted.lines() {
        let is_path = |(_, value): (&str, &str)| value.starts_with(home.to_str().unwrap());
        if line.split_once(['=', ' ']).is_some_and(is_path) {
            let within = skyarchs[..2]
                .iter()
                .any(|s| line.contains(s.to_str().unwrap()));
            assert!(within, "{line}");
        }
    }

    // Nor does what they do with theirs reach skyarch's.
    run(claude_code::Places::user().unwrap().sign_in(&passing, None));
    run(codex::Places::user()
        .unwrap()
        .sign_in(&passing, None, false));
    let ours = || {
        let mut found = BTreeMap::new();
        all_in(&skyarchs[1], &[], &mut found);
        found
    };
    let had = ours();
    for (name, args) in [("claude", ["auth", "logout"]), ("codex", ["logout", "-c"])] {
        assert!(Command::new(name).args(args).status().unwrap().success());
    }
    assert!(!home.join(".claude/.credentials.json").exists());
    assert!(!home.join(".codex/auth.json").exists());
    assert_eq!(ours(), had);
    for agent in agents {
        assert_eq!(signed_out(agent), Some(false), "{}", agent.id);
    }
    fs::remove_file(home.join(".local/bin/claude")).unwrap();
    fs::remove_dir_all(home.join(".local/share/claude")).unwrap();
    assert_eq!(signed_out(claude), Some(false));

    // Removed, skyarch's leaves theirs as it is.
    let before = theirs();
    fs::remove_dir_all(skyarchs[1].join("claude-code")).unwrap();
    fs::remove_dir_all(skyarchs[1].join("codex")).unwrap();
    for agent in agents {
        assert_eq!(agent.installed(), None);
    }
    assert_eq!(theirs(), before);
}
