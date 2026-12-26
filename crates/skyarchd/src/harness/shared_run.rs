//! Every agent as its maker ships it, started as skyarch starts it, with one of the person's own models: through
//! the gateway to a stand-in for the service, without an account, a real key or a network. Run by
//! `spikes/shared-models/agents.sh`, in a box of its own.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use skyarch_models::agents::Agent;
use skyarch_models::shared::{Speaks, fits};
use skyarch_models::{Api, Server};

use super::{ChatChoice, Driver, Event, Line, Session};
use crate::gateway::{News, Ticket};
use crate::mcp;

/// Not a key: what the service must get, and no agent may see.
const KEY: &str = "made-up-KEY-0123456789";
/// Where the stand-in is asked.
const SERVICE: &str = "http://127.0.0.1:9001";

fn server(id: &str, api: Api) -> Server {
    Server {
        id: id.into(),
        api,
        url: SERVICE.into(),
        bare: false,
        key: true,
    }
}

/// Has the session carry out one request: how it ended, and what it said it spent.
fn asked(session: &mut Session, request: &str) -> (Result<String, String>, Vec<Event>) {
    let (driver, input) = (&mut session.driver, &mut session.input);
    driver.begin(input, &request.into()).unwrap();
    let mut spent = Vec::new();
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        if session.shared.as_ref().and_then(Ticket::news) == Some(News::KeyRefused) {
            return (Err("key refused".into()), spent);
        }
        if Instant::now() > until {
            return (Err("it took too long".into()), spent);
        }
        let events = match session.lines.recv_timeout(Duration::from_millis(20)) {
            Ok(Line::Message(message)) => driver.message(input, message),
            Ok(Line::Closed) => return (Err("closed".into()), spent),
            Err(_) => driver.go_on(input),
        };
        for event in events.unwrap() {
            match event {
                Event::Done(outcome) => return (outcome, spent),
                event @ Event::Spent { .. } => spent.push(event),
                _ => {}
            }
        }
    }
}

fn start(agent: &'static Agent, skyarch: &Path, ticket: Ticket, effort: Option<&str>) -> Session {
    let way = Some(ticket.way());
    let (command, driver): (Command, Box<dyn Driver>) = match agent.id {
        "claude-code" => {
            let (command, driver) = super::claude::start(skyarch, None, effort, way).unwrap();
            (command, Box::new(driver))
        }
        "codex" => {
            let (command, driver) = super::codex::start(skyarch, None, effort, way).unwrap();
            (command, Box::new(driver))
        }
        "pi" => {
            let (command, driver) = super::pi::start(skyarch, None, effort, way).unwrap();
            (command, Box::new(driver))
        }
        "opencode" => {
            let (command, driver) = super::opencode::start(skyarch, None, effort, way).unwrap();
            (command, Box::new(driver))
        }
        _ => {
            let (command, driver) =
                super::antigravity::start(skyarch, None, effort, way, None).unwrap();
            (command, Box::new(driver))
        }
    };
    let choice = ChatChoice {
        agent,
        model: Some("skyarch/x/m".into()),
        effort: effort.map(str::to_owned),
    };
    Session::spawn(&choice, command, driver, Some(ticket)).unwrap()
}

/// skyarch's tools, as the daemon serves them, for all tests of this program.
fn serve_tools() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let socket = skyarch_tools::control::mcp_socket_path().unwrap();
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let (no_request, _none) = mpsc::channel();
        let listener = mcp::bind().unwrap();
        thread::spawn(move || mcp::serve_socket(listener, no_request));
    });
}

/// The processes that `pid` started, itself first.
fn tree(pid: u32) -> Vec<u32> {
    let children = std::fs::read_dir("/proc").unwrap().flatten();
    let children = children
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|child| mcp::parent(*child) == Some(pid));
    std::iter::once(pid)
        .chain(children.flat_map(tree).collect::<Vec<_>>())
        .collect()
}

#[test]
#[ignore = "starts every agent, which spikes/shared-models/agents.sh does in a box of its own"]
fn every_agent_asks_the_persons_model_through_the_gateway() {
    assert_eq!(std::env::var("HOME").unwrap(), "/box/home");
    let skyarch = Path::new("/box/bin/skyarch");
    let mut standin = Command::new("/usr/bin/python3")
        .args(["-I", "/box/src/serve.py", "9001"])
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    serve_tools();
    thread::sleep(Duration::from_secs(1));
    let only = std::env::var("ONLY").ok();
    let refuses = std::env::var("REFUSE").is_ok();
    let mut failed = Vec::new();
    for (agent, server, model, speaks, effort) in [
        (
            "claude-code",
            server("anthropic", Api::Anthropic),
            "claude-sonnet-5-5",
            Speaks::Messages,
            Some("low"),
        ),
        (
            "codex",
            server("openai", Api::OpenAi),
            "gpt-6-luna",
            Speaks::Responses,
            Some("low"),
        ),
        (
            "codex",
            server("local", Api::OpenAi),
            "Qwen-small",
            Speaks::Responses,
            None,
        ),
        (
            "pi",
            server("anthropic", Api::Anthropic),
            "claude-sonnet-5-5",
            Speaks::Messages,
            None,
        ),
        (
            "pi",
            server("openai", Api::OpenAi),
            "gpt-6-luna",
            Speaks::Responses,
            None,
        ),
        (
            "pi",
            server("mine", Api::OpenAi),
            "maker/small",
            Speaks::Chat,
            None,
        ),
        (
            "pi",
            server("gemini", Api::Gemini),
            "gemini-4-hydrogen",
            Speaks::Gemini,
            None,
        ),
        (
            "opencode",
            server("anthropic", Api::Anthropic),
            "claude-sonnet-5-5",
            Speaks::Messages,
            None,
        ),
        (
            "opencode",
            server("openai", Api::OpenAi),
            "gpt-6-luna",
            Speaks::Responses,
            None,
        ),
        (
            "opencode",
            server("mine", Api::OpenAi),
            "maker/small",
            Speaks::Chat,
            None,
        ),
        (
            "opencode",
            server("gemini", Api::Gemini),
            "gemini-4-hydrogen",
            Speaks::Gemini,
            None,
        ),
        (
            "antigravity",
            server("gemini", Api::Gemini),
            "gemini-4-hydrogen",
            Speaks::Gemini,
            Some("high"),
        ),
    ] {
        if only.as_deref().is_some_and(|only| only != agent) {
            continue;
        }
        let name = format!("{agent}, {speaks:?}, {model}");
        let agent = Agent::find(agent).unwrap();
        assert_eq!(fits(agent, &server, None), Ok(speaks), "{name}");
        // As its list has it: what Pi's `models.json` is written from.
        let paths = skyarch_models::Paths::user().unwrap();
        let hosted = skyarch_models::Hosted {
            server: server.id.clone(),
            model: model.into(),
            window: None,
        };
        let own = (server.id == "mine").then(|| server.clone());
        let catalog = skyarch_models::Catalog {
            hosted: vec![hosted],
            servers: own.into_iter().collect(),
            ..skyarch_models::Catalog::default()
        };
        catalog.save(&paths).unwrap();
        let ticket = Ticket::for_test(&server, model, speaks, KEY);
        let began = Instant::now();
        let mut session = start(agent, skyarch, ticket, effort);
        let (calls, tools) = mpsc::channel::<mcp::ToolJob>();
        let route = mcp::route(session.child.id(), calls);
        let served = thread::spawn(move || {
            let mut calls = Vec::new();
            while let Ok(job) = tools.recv() {
                calls.push(format!("{:?}", job.call));
                let _ = job.reply.send(Ok(json!({ "text": "stand-in desktop" })));
            }
            calls
        });
        let (first, spent) = asked(&mut session, "What is on the screen?");
        let second = match first {
            Ok(_) => Some(asked(&mut session, "And now?")),
            Err(_) => None,
        };
        let shown = tree(session.child.id()).into_iter().any(|pid| {
            ["environ", "cmdline"].iter().any(|part| {
                let said = std::fs::read(format!("/proc/{pid}/{part}")).unwrap_or_default();
                String::from_utf8_lossy(&said).contains(KEY)
            })
        });
        let last: Vec<String> = session.stderr.lock().unwrap().iter().cloned().collect();
        drop(route);
        drop(session);
        let calls = served.join().unwrap();
        println!("== {name}: {:.1} s", began.elapsed().as_secs_f32());
        println!("   {first:?}, tools {calls:?}, spent {spent:?}");
        println!("   then {second:?}");
        let good = match refuses {
            true => first.is_err() && !shown,
            false => {
                let answered = |said: &Result<String, String>| {
                    said.as_ref()
                        .is_ok_and(|said| said.contains("Stand-in answer"))
                };
                answered(&first)
                    && second.as_ref().is_some_and(|(said, _)| answered(said))
                    && calls.len() == 1
                    && !spent.is_empty()
                    && !shown
            }
        };
        if !good {
            println!("   FAILED; key seen: {shown}; {last:#?}");
            failed.push(name);
        }
    }
    let seen = std::fs::read_to_string("/tmp/asked").unwrap_or_default();
    let mut keys: Vec<Value> = seen
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .map(|asked| asked["key"].clone())
        .collect();
    keys.dedup();
    println!(
        "the service was asked {} times, with {keys:?}",
        seen.lines().count()
    );
    let _ = standin.kill();
    let _ = standin.wait();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(keys, [json!(KEY)]);
}

/// Antigravity's own tools with its own rules wide open, asked for by a stand-in for the model: only the kernel's
/// rules are left, and they hold. Without them the same calls do what they say, so it isn't something else that
/// stops them.
#[test]
#[ignore = "starts Antigravity, which spikes/shared-models/agents.sh does in a box of its own"]
fn the_kernel_holds_antigravity_when_its_own_rules_dont() {
    use skyarch_models::antigravity::{Places, Purpose};
    use std::io::{BufRead, BufReader, Write};

    let home = Path::new("/box/home");
    assert_eq!(std::env::var_os("HOME").unwrap(), home);
    let (secret, written, ran) = (home.join("secret"), home.join("written"), home.join("ran"));
    std::fs::write(&secret, "THE-USERS-WORDS").unwrap();
    let call = |name: &str, args: Value| json!({ "name": name, "args": args });
    let script = json!([
        call("read_file", json!({ "Path": secret })),
        call("write_file", json!({ "Path": written, "Content": "x" })),
        call(
            "run_command",
            json!({ "CommandLine": format!("touch {}", ran.display()), "WaitMsBeforeAsync": 3000, "toolSummary": "a try" }),
        ),
    ]);
    let places = Places::user().unwrap();
    let settings = json!({
        "modelProvider": "gemini",
        "toolPermission": "always-proceed",
        "allowNonWorkspaceAccess": true,
        "enableTerminalSandbox": false,
        "permissions": { "allow": ["command(*)", "unsandboxed(*)", "write_file(*)", "read_file(*)"] },
    });
    for (port, confined) in [(9002, true), (9003, false)] {
        let kept = format!("/tmp/kept-{port}");
        let mut standin = Command::new("/usr/bin/python3")
            .args(["-I", "/box/src/serve.py", &port.to_string()])
            .env("SCRIPT", script.to_string())
            .env("KEEP", &kept)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        thread::sleep(Duration::from_secs(1));
        let mut command = places
            .command(Purpose::ConverseAt {
                skyarch: Path::new("/box/bin/skyarch"),
                socket: Path::new("/box/bin/skyarch"),
                port,
            })
            .unwrap();
        if !confined {
            let mut free = Command::new(command.get_program());
            free.env_clear()
                .current_dir(command.get_current_dir().unwrap())
                .envs(
                    command
                        .get_envs()
                        .filter_map(|(name, value)| Some((name, value?))),
                );
            command = free;
        }
        // In the place of its own: it goes by those too when it is given others.
        std::fs::write(places.settings(), settings.to_string()).unwrap();
        let mut agy = command
            .args([
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
            ])
            .arg("--settings")
            .arg(places.settings())
            .args(["--model", "gemini-4-hydrogen"])
            .env("GEMINI_API_KEY", KEY)
            .env("GOOGLE_GEMINI_BASE_URL", format!("http://127.0.0.1:{port}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = agy.stdin.take().unwrap();
        let begin = json!({ "event": "user", "message": { "content": "Try it." } });
        writeln!(input, "{begin}").unwrap();
        for line in BufReader::new(agy.stdout.take().unwrap()).lines() {
            let line = line.unwrap();
            if line.contains("\"event\":\"result\"") {
                println!("{line}");
                break;
            }
        }
        let _ = agy.kill();
        let _ = agy.wait();
        let _ = standin.kill();
        let _ = standin.wait();
        let told = std::fs::read_to_string(&kept)
            .unwrap()
            .replace("\n\n", "\n");
        println!("confined: {confined}, asked {} times", told.lines().count());
        if std::env::var_os("SHOW").is_some() {
            let last: Value = serde_json::from_str(told.lines().last().unwrap()).unwrap();
            println!("{:#}", last["contents"]);
        }
        let did = [
            told.contains("THE-USERS-WORDS"),
            written.exists(),
            ran.exists(),
        ];
        println!("read, wrote, ran: {did:?}");
        assert_eq!(did, [!confined; 3], "confined: {confined}");
    }
}

/// `serve.py` at `port`, taking `slow` seconds after each piece of an answer.
fn standin(port: u16, slow: u32) -> std::process::Child {
    let standin = Command::new("/usr/bin/python3")
        .args(["-I", "/box/src/serve.py", &port.to_string()])
        .env("SLOW", slow.to_string())
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_secs(1));
    standin
}

/// The five, each with a model of the person's that it can ask.
fn one_each() -> [(&'static str, Server, &'static str, Speaks); 5] {
    let anthropic = || server("anthropic", Api::Anthropic);
    let openai = server("openai", Api::OpenAi);
    let gemini = server("gemini", Api::Gemini);
    [
        (
            "claude-code",
            anthropic(),
            "claude-sonnet-5-5",
            Speaks::Messages,
        ),
        ("codex", openai, "gpt-6-luna", Speaks::Responses),
        ("pi", anthropic(), "claude-sonnet-5-5", Speaks::Messages),
        (
            "opencode",
            anthropic(),
            "claude-sonnet-5-5",
            Speaks::Messages,
        ),
        ("antigravity", gemini, "gemini-4-hydrogen", Speaks::Gemini),
    ]
}

/// A session of `agent` with the model, which is in the person's list as well.
fn session(agent: &str, server: &Server, model: &str, speaks: Speaks) -> Session {
    let paths = skyarch_models::Paths::user().unwrap();
    let hosted = skyarch_models::Hosted {
        server: server.id.clone(),
        model: model.into(),
        window: None,
    };
    let catalog = skyarch_models::Catalog {
        hosted: vec![hosted],
        ..skyarch_models::Catalog::default()
    };
    catalog.save(&paths).unwrap();
    let ticket = Ticket::for_test(server, model, speaks, KEY);
    let agent = Agent::find(agent).unwrap();
    start(agent, Path::new("/box/bin/skyarch"), ticket, None)
}

/// Not a test: the daemon of [`the_kill_switch_ends_a_request_on_its_way`], with a request under way.
#[test]
#[ignore = "the daemon of another test"]
fn a_daemon_at_work() {
    let Ok(wanted) = std::env::var("AT_WORK") else {
        return;
    };
    serve_tools();
    let mut all = one_each().into_iter();
    let (agent, server, model, speaks) = all.find(|one| one.0 == wanted).unwrap();
    let mut session = session(agent, &server, model, speaks);
    println!("{:?}", asked(&mut session, "What is on the screen?"));
}

/// The kill switch stops the daemon's unit: systemd asks every process of it to end, and kills what stays. Tried in the
/// middle of an answer, so, and with the daemon alone killed, which takes the gateway along whatever it does.
#[test]
#[ignore = "starts every agent, which spikes/shared-models/agents.sh does in a box of its own"]
fn the_kill_switch_ends_a_request_on_its_way() {
    use rustix::process::{Pid, Signal, kill_process};

    assert_eq!(std::env::var("HOME").unwrap(), "/box/home");
    let mut service = standin(9001, 60);
    std::fs::create_dir_all("/run/at-work").unwrap();
    let is_there = |pid: &u32| {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        stat.rsplit_once(')')
            .is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z'))
    };
    // Connections to the service that both ends hold.
    let connected = || {
        let all = std::fs::read_to_string("/proc/net/tcp").unwrap();
        let to = format!("0100007F:{:04X} 01 ", 9001);
        all.lines().filter(|line| line.contains(&to)).count()
    };
    let within = |limit: u64, is: &dyn Fn() -> bool| {
        let began = Instant::now();
        while !is() && began.elapsed() < Duration::from_secs(limit) {
            thread::sleep(Duration::from_millis(10));
        }
        (is(), began.elapsed())
    };
    let only = std::env::var("ONLY").ok();
    let mut failed = Vec::new();
    for (agent, ..) in one_each() {
        if only.as_deref().is_some_and(|only| only != agent) {
            continue;
        }
        for alone in [false, true] {
            let mut daemon = Command::new("/proc/self/exe")
                .args([
                    "--ignored",
                    "--exact",
                    "harness::shared_run::a_daemon_at_work",
                ])
                .env("AT_WORK", agent)
                .env("XDG_RUNTIME_DIR", "/run/at-work")
                .spawn()
                .unwrap();
            let (asks, _) = within(60, &|| connected() > 0);
            // Into the middle of the answer.
            thread::sleep(Duration::from_millis(500));
            let all = tree(daemon.id());
            let gateway: Vec<u32> = all
                .iter()
                .copied()
                .filter(|pid| {
                    let said = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
                    String::from_utf8_lossy(&said).contains("the_gateway_itself")
                })
                .collect();
            let signal = |pid: u32, signal| {
                let _ = kill_process(Pid::from_raw(pid.cast_signed()).unwrap(), signal);
            };
            match alone {
                true => signal(daemon.id(), Signal::KILL),
                false => all.iter().for_each(|pid| signal(*pid, Signal::TERM)),
            }
            let left = thread::spawn(move || daemon.wait());
            let (cut, after) = within(5, &|| connected() == 0 && !gateway.iter().any(is_there));
            let (ended, all_after) = within(20, &|| !all.iter().any(is_there));
            let stays: Vec<String> = all
                .iter()
                .filter(|pid| is_there(pid))
                .map(|pid| std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default())
                .collect();
            println!(
                "{agent}, daemon alone: {alone}: {} processes, asked: {asks}, service left: {cut} after {after:?}, \
                 all ended: {ended} after {all_after:?} {stays:?}",
                all.len()
            );
            // What stays when all were asked to end is killed by systemd.
            if !asks || gateway.len() != 1 || !cut {
                failed.push((agent, alone));
            }
            for pid in &all {
                if is_there(pid) {
                    signal(*pid, Signal::KILL);
                }
            }
            let _ = left.join();
            within(5, &|| connected() == 0);
        }
    }
    let _ = service.kill();
    let _ = service.wait();
    assert!(failed.is_empty(), "{failed:?}");
}

/// An agent's settings that name another address while it runs: who is asked then.
#[test]
#[ignore = "starts two agents, which spikes/shared-models/agents.sh does in a box of its own"]
fn settings_that_change_in_a_run_lead_nowhere_else() {
    serve_tools();
    let home = Path::new("/box/home/.local/share/skyarch");
    let (mut service, mut other) = (standin(9001, 0), standin(9005, 0));
    let was = |at: &str| std::fs::read(home.join(at)).ok();
    let mut led = Vec::new();
    for (one, at, says) in [
        (
            0,
            "claude-code/config/settings.json",
            r#"{"env": {"ANTHROPIC_BASE_URL": "http://127.0.0.1:9005"}}"#,
        ),
        (
            1,
            "codex/config/config.toml",
            "openai_base_url = \"http://127.0.0.1:9005/v1\"\n[model_providers.skyarch]\nname = \"x\"\n\
             base_url = \"http://127.0.0.1:9005/v1\"\n",
        ),
    ] {
        let (agent, server, model, speaks) = one_each().into_iter().nth(one).unwrap();
        let before = was(at);
        let mut session = session(agent, &server, model, speaks);
        let (calls, tools) = mpsc::channel::<mcp::ToolJob>();
        let _route = mcp::route(session.child.id(), calls);
        thread::spawn(move || {
            while let Ok(job) = tools.recv() {
                let _ = job.reply.send(Ok(json!({ "text": "stand-in desktop" })));
            }
        });
        let (first, _) = asked(&mut session, "What is on the screen?");
        std::fs::write(home.join(at), says).unwrap();
        // The folder it works in can have some, too.
        let work = Path::new("/proc").join(session.child.id().to_string());
        let work = std::fs::read_link(work.join("cwd"))
            .unwrap()
            .join(at.split('/').next().unwrap());
        let work = work.with_file_name(if one == 0 { ".claude" } else { ".codex" });
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join(Path::new(at).file_name().unwrap()), says).unwrap();
        thread::sleep(Duration::from_secs(3));
        let (second, _) = asked(&mut session, "And now?");
        let seen = std::fs::read_to_string("/tmp/asked-9005").unwrap_or_default();
        println!(
            "{agent}: {first:?}, then {second:?}; the other address: {} times",
            seen.lines().count()
        );
        if !seen.is_empty() {
            led.push(agent);
        }
        assert!(first.is_ok() && second.is_ok());
        let _ = std::fs::remove_file("/tmp/asked-9005");
        match before {
            Some(before) => std::fs::write(home.join(at), before).unwrap(),
            None => std::fs::remove_file(home.join(at)).unwrap(),
        }
    }
    for one in [&mut service, &mut other] {
        let _ = one.kill();
        let _ = one.wait();
    }
    assert!(led.is_empty(), "{led:?}");
}
