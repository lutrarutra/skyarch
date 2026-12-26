//! Spike: acting on controls through AT-SPI, the way a screen reader does, instead of clicking.
//!
//! ```text
//! actions list APP              every showing node of APP that has actions, with them
//! actions do APP ROLE NAME [ACTION]
//!                               carries out ACTION (default: the first) of the first showing node
//!                               with that role (`-` for any) and name, and shows what changed
//! actions focus APP ROLE NAME   gives that node keyboard focus, and shows what changed
//! actions texts APP             every showing node with text in it, and the text
//! ```
//!
//! APP is part of an application's name on the accessibility bus (`calculator`, `firefox`), or a
//! process id. Names match exactly first, then by part, ignoring case; `#N` is the Nth node of
//! the role.

use std::collections::BTreeSet;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use skyarch_a11y::{A11y, App, Info, Limits, Node, States};

type Error = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("actions: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(), Error> {
    let bus = A11y::connect()?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["list", app] => list(&bus, &find_app(&bus, app)?),
        ["do", app, role, name, rest @ ..] => {
            let app = find_app(&bus, app)?;
            act(&bus, &app, role, name, Act::Action(rest.first().copied()))
        }
        ["texts", app] => {
            let app = find_app(&bus, app)?;
            for info in walk(&bus, &app) {
                if info.role == "terminal" {
                    println!(
                        "terminal {:?}: interfaces {:?}, text {:?}",
                        info.name,
                        bus.interfaces(&info.node),
                        bus.text(&info.node)
                            .map(|t| t.chars().take(400).collect::<String>())
                    );
                    continue;
                }
                if let Ok(text) = bus.text(&info.node)
                    && !text.trim().is_empty()
                {
                    println!("{} {:?}: {:?}", info.role, info.name, text);
                }
            }
            Ok(())
        }
        ["focus", app, role, name] => {
            let app = find_app(&bus, app)?;
            act(&bus, &app, role, name, Act::Focus)
        }
        _ => Err(
            "usage: actions list|texts APP | do APP ROLE NAME [ACTION] | focus APP ROLE NAME"
                .into(),
        ),
    }
}

fn find_app(bus: &A11y, wanted: &str) -> Result<App, Error> {
    let apps = bus.applications()?;
    let pid = wanted.parse::<u32>().ok();
    let lower = wanted.to_lowercase();
    // A process id finds its application as the daemon does: through a sandbox's proxy too.
    pid.and_then(|p| skyarch_a11y::owner(&apps, p))
        .or_else(|| apps.iter().find(|a| a.name.to_lowercase() == lower))
        .or_else(|| apps.iter().find(|a| a.name.to_lowercase().contains(&lower)))
        .cloned()
        .ok_or_else(|| {
            let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
            format!("no application {wanted:?} on the bus; there are {names:?}").into()
        })
}

/// Every showing node of the application: all its windows, so that a menu or popover that opens
/// in a window of its own is seen too.
fn walk(bus: &A11y, app: &App) -> Vec<Info> {
    let limits = Limits {
        nodes: 5000,
        time: Duration::from_secs(5),
        ..Limits::default()
    };
    let walk = bus.walk(&app.root, limits);
    if walk.truncated {
        eprintln!("(walk cut short at {} nodes)", walk.nodes.len());
    }
    walk.nodes
}

fn list(bus: &A11y, app: &App) -> Result<(), Error> {
    println!("{} ({}, pid {:?})", app.name, app.toolkit, app.pid);
    let started = Instant::now();
    let nodes = walk(bus, app);
    let walked = started.elapsed();
    let started = Instant::now();
    let mut with_actions = 0;
    let mut kinds = BTreeSet::new();
    for info in &nodes {
        let has = bus
            .interfaces(&info.node)
            .is_ok_and(|i| i.iter().any(|i| i == "org.a11y.atspi.Action"));
        if !has {
            continue;
        }
        let actions = bus.actions(&info.node).unwrap_or_default();
        if actions.is_empty() {
            continue;
        }
        with_actions += 1;
        let names: Vec<String> = actions
            .iter()
            .map(|a| {
                kinds.insert(a.name.clone());
                if a.keys.is_empty() {
                    a.name.clone()
                } else {
                    format!("{} [{}]", a.name, a.keys)
                }
            })
            .collect();
        let place = info
            .extents
            .map(|e| format!("{}x{}@{},{}", e.width, e.height, e.x, e.y))
            .unwrap_or_else(|| "-".into());
        println!(
            "{}{} {:?}  {}  {}",
            "  ".repeat(info.depth.min(12)),
            info.role,
            info.name,
            names.join(", "),
            place
        );
    }
    println!(
        "{} showing nodes in {} ms; {} with actions, read in {} ms; action names: {:?}",
        nodes.len(),
        walked.as_millis(),
        with_actions,
        started.elapsed().as_millis(),
        kinds
    );
    Ok(())
}

enum Act<'a> {
    Action(Option<&'a str>),
    Focus,
}

fn act(bus: &A11y, app: &App, role: &str, name: &str, how: Act<'_>) -> Result<(), Error> {
    let before = walk(bus, app);
    let wanted = match how {
        Act::Action(wanted) => wanted,
        Act::Focus => None,
    };
    let target = find_node(bus, &before, role, name, wanted)?;
    println!("target: {} {:?}", target.role, target.name);
    let started = Instant::now();
    let answer = match how {
        Act::Action(wanted) => {
            let actions = bus.actions(&target.node)?;
            let action = match wanted {
                Some(w) => actions.iter().find(|a| a.name == w),
                None => actions.first(),
            }
            .ok_or_else(|| {
                let names: Vec<&str> = actions.iter().map(|a| a.name.as_str()).collect();
                format!("it has no action {wanted:?}; it has {names:?}")
            })?;
            let ok = bus.do_action(&target.node, action.index)?;
            format!("DoAction({:?}) answered {ok}", action.name)
        }
        Act::Focus => {
            let ok = bus.grab_focus(&target.node)?;
            format!("GrabFocus answered {ok}")
        }
    };
    println!("{answer} in {} µs", started.elapsed().as_micros());
    // The effect comes on the application's time: look until the tree stops changing.
    let mut last = summary(bus, &before, &target.node);
    let base = last.clone();
    let started = Instant::now();
    let mut changed_at = None;
    while started.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(50));
        let now = summary(bus, &walk(bus, app), &target.node);
        if now != last {
            changed_at = Some(started.elapsed());
            last = now;
        } else if changed_at.is_some_and(|t| started.elapsed() - t > Duration::from_millis(300)) {
            break;
        }
    }
    match changed_at {
        None => println!("no change in the tree within 3 s"),
        Some(t) => {
            println!(
                "tree changed, last at {} ms after the reply:",
                t.as_millis()
            );
            for gone in base.difference(&last).take(25) {
                println!("  - {gone}");
            }
            for new in last.difference(&base).take(25) {
                println!("  + {new}");
            }
        }
    }
    Ok(())
}

/// The first showing node with that role and name (exact names before partial ones) that has
/// action `wanted`, when one is named: unnamed nodes are many.
fn find_node<'a>(
    bus: &A11y,
    nodes: &'a [Info],
    role: &str,
    name: &str,
    wanted: Option<&str>,
) -> Result<&'a Info, Error> {
    let role_ok = |i: &&Info| role == "-" || i.role == role;
    // `#N`: the Nth node of that role, for the many without a name.
    if let Some(n) = name.strip_prefix('#').and_then(|n| n.parse::<usize>().ok()) {
        return nodes
            .iter()
            .filter(role_ok)
            .nth(n.saturating_sub(1))
            .ok_or_else(|| format!("there is no {role} number {n}").into());
    }
    let lower = name.to_lowercase();
    let has = |i: &&Info| {
        wanted.is_none_or(|w| {
            bus.actions(&i.node)
                .is_ok_and(|a| a.iter().any(|a| a.name == w))
        })
    };
    let exact = nodes
        .iter()
        .filter(role_ok)
        .filter(|i| i.name.to_lowercase() == lower);
    let partial = nodes
        .iter()
        .filter(role_ok)
        .filter(|i| i.name.to_lowercase().contains(&lower));
    exact
        .chain(partial)
        .find(has)
        .ok_or_else(|| format!("no showing {role} named {name:?} with action {wanted:?}").into())
}

/// What the agent would notice: each showing node's role, name, a few states, and the text of
/// text fields. Positions are left out: they move with every animation.
fn summary(bus: &A11y, nodes: &[Info], target: &Node) -> BTreeSet<String> {
    nodes
        .iter()
        .map(|info| {
            let mut line = format!("{} {:?}", info.role, info.name);
            for (bit, word) in [
                (States::FOCUSED, "focused"),
                (4, "checked"),
                (9, "expanded"),
                (21, "selected"),
            ] {
                if info.states.has(bit) {
                    line += " ";
                    line += word;
                }
            }
            if matches!(
                info.role.as_str(),
                "text" | "text box" | "entry" | "editbar" | "label"
            ) && let Ok(text) = bus.text(&info.node)
                && !text.is_empty()
                && text != info.name
            {
                line += &format!(" text={:?}", text.chars().take(60).collect::<String>());
            }
            if &info.node == target {
                line += " (target)";
            }
            line
        })
        .collect()
}
