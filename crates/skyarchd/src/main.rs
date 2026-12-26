//! `skyarchd`: the skyarch agent daemon.
//!
//! Runs as a systemd user service from a fixed path (`/usr/bin/skyarchd`), so Hyprland's
//! permission rules can name it. It owns perception and input; the `skyarch` tool (and later the
//! agent loop and the shell) talk to it over a control socket. Every request is recorded in the
//! audit log.
//!
//! Threads: one accepts connections and one serves each, on the control socket and on the MCP
//! server's. The desktop, the agent and the audit log are in the seat (`seat.rs`), which one
//! thread holds at a time. Each request in words runs on a thread of its own, and requests take
//! turns at the seat: they let go of it while they wait for the model or for the person's
//! approval, which may take as long as it takes. Other calls (a direct
//! action, a screenshot) and a developer's MCP tool calls get a short thread each. The desktop
//! thread starts them all, never waiting for the seat itself, and keeps the latest frame of every
//! monitor while nothing else holds it.

mod agent;
mod approvals;
mod arranging;
mod attachments;
mod audit;
mod away;
mod builds;
mod bus;
mod card;
mod chats;
mod coders;
mod commands;
mod compared;
mod context;
mod controls;
mod desktop;
mod develop;
mod displays;
mod entries;
mod gateway;
mod granted;
mod harness;
mod input;
mod insert;
mod instructions;
mod kitty;
mod left;
mod limits;
mod line;
mod llama;
mod load;
mod looks;
mod mcp;
mod menus;
mod messages;
mod meter;
mod model;
mod names_data;
mod night;
mod numbers;
mod nvidia;
mod overview;
mod own;
mod own_data;
mod packages;
mod pages;
mod pictures;
mod pointed;
mod policy;
mod popups;
mod private;
mod processes;
mod pulse;
mod qt;
mod questions;
mod repeats;
mod route;
mod saved;
mod screenshots;
mod seat;
mod secrets;
mod server;
mod settings;
mod settled;
mod shortcuts;
mod skills;
mod software;
mod spend;
mod start;
mod startup;
mod stops;
mod talk_key;
mod theirs;
mod todo;
mod trash;
mod updates;
mod usage;
mod vendor;
mod voice;
mod zle;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use skyarch_apps::Apps;
use skyarch_hypr::{Instance, Window};
use skyarch_tools::control::{Call, Reply};

use crate::agent::{Agent, Grammar, Rest};
use crate::approvals::Approvals;
use crate::attachments::{Attachment, mentioned, picture};
use crate::audit::{Audit, Peer};
use crate::chats::{Chats, State, Stopped};
use crate::desktop::{Desktop, Error, Place};
use crate::displays::Displays;
use crate::harness::Harnesses;
use crate::mcp::ToolJob;
use crate::night::Night;
use crate::overview::Lens;
use crate::pictures::Camera;
use crate::questions::Questions;
use crate::route::Route;
use crate::screenshots::Screens;
use crate::seat::{Held, Seat, Taken};
use crate::server::Job;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How long to wait for Hyprland at startup: the service may start while it is still coming up.
const HYPRLAND_WAIT: Duration = Duration::from_secs(10);
/// The longest a request waits while frames are collected.
const PUMP: Duration = Duration::from_millis(10);

fn main() -> ExitCode {
    let arg = std::env::args().nth(1);
    // Tidying up after a daemon that may be a broken build is always the official one's.
    if arg.as_deref() != Some("--put-back") {
        skyarch_own::hand_over("skyarchd");
    }
    match arg.as_deref() {
        Some("--version" | "-V") => {
            println!("skyarchd {VERSION}");
            ExitCode::SUCCESS
        }
        // What systemd runs after the daemon ended, however it did.
        Some("--put-back") => {
            attachments::clear();
            match displays::recover() {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("skyarchd: the displays aren't as they were: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        // What the daemon starts for the agents that use a model the person has a key for.
        Some(skyarch_gateway::ARGUMENT) => match skyarch_gateway::program() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("skyarchd: gateway: {e}");
                ExitCode::FAILURE
            }
        },
        // What the daemon starts to read a picture.
        Some(picture::ARGUMENT) => picture::program(std::env::args().nth(2).as_deref()),
        Some("--help" | "-h") => {
            println!(
                "skyarchd {VERSION}: the skyarch agent daemon\n\n\
                 Usage: skyarchd [--version | --help | --put-back]\n\n\
                 Without arguments, serves the control socket in $XDG_RUNTIME_DIR/skyarch/ \
                 until stopped. Normally started by systemd (skyarchd.service). With \
                 --put-back, only undoes a display layout that was being tried when it ended."
            );
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("skyarchd: unknown argument {other:?}; see --help");
            ExitCode::from(2)
        }
        // Threads may still hear and speak: see `skyarch_voice::exit`.
        None => match run() {
            Ok(()) => skyarch_voice::exit(0),
            Err(e) => fatal(&e),
        },
    }
}

fn run() -> Result<(), Error> {
    let audit = Audit::open()?;
    let audit_path = audit.path().to_owned();
    let (listener, socket) = server::bind()?;
    // No other daemon runs, as the socket is this one's.
    numbers::start(audit_path.parent().expect("the log is in a folder"));
    attachments::clear();
    let mcp_listener = mcp::bind()?;
    let (jobs, queue) = mpsc::channel();
    let (tool_jobs, tools) = mpsc::channel();
    let (started, startup) = mpsc::channel();
    let bus_jobs = jobs.clone();
    thread::Builder::new()
        .name("desktop".into())
        .spawn(move || desktop_thread(queue, tools, bus_jobs, audit, started))?;
    thread::Builder::new()
        .name("mcp".into())
        .spawn(move || mcp::serve_socket(mcp_listener, tool_jobs))?;
    // The desktop thread reports whether it reached Hyprland; past that, it ends the process
    // itself if the desktop goes away.
    let summary = startup.recv().map_err(|_| "the desktop thread died")??;
    eprintln!(
        "skyarchd {VERSION}: {summary}; listening on {}; audit log {}",
        socket.display(),
        audit_path.display()
    );
    thread::Builder::new().name("tidy".into()).spawn(|| {
        let store = software::Store::here();
        store.tidy();
        // Those installed without skyarch too.
        store.places().have_browsers_tell();
    })?;
    server::serve(listener, jobs)?;
    Ok(())
}

fn desktop_thread(
    queue: Receiver<Job>,
    tools: Receiver<ToolJob>,
    jobs: Sender<Job>,
    audit: Audit,
    started: Sender<Result<String, Error>>,
) {
    let mut desktop = match connect() {
        Ok(desktop) => {
            let _ = started.send(Ok(format!("{desktop:?}")));
            desktop
        }
        Err(e) => {
            let _ = started.send(Err(e));
            return;
        }
    };
    usage::start(desktop.hyprland().clone());
    startup::recover(desktop.hyprland());
    if let Err(e) = displays::recover() {
        eprintln!("skyarchd: the displays aren't as they were: {e}");
    }
    let displays = Displays::new(desktop.hyprland().clone());
    let night = Night::start(displays.clone());
    let light = night.clone();
    displays::start(displays.clone(), move || light.look());
    own::start(desktop.hyprland().clone(), desktop.own().clone());
    let chats = Arc::new(Chats::default());
    let approvals = Approvals::new(chats.clone());
    let questions = Questions::new(chats.clone());
    let status = match bus::Status::start(
        jobs.clone(),
        approvals.clone(),
        questions.clone(),
        chats.clone(),
        displays.clone(),
        night.clone(),
        desktop.locked().clone(),
    ) {
        Ok(status) => Some(status),
        Err(e) => {
            eprintln!("skyarchd: not on the session bus, so the shell shows the agent as off: {e}");
            None
        }
    };
    meter::start(status.as_ref().map(bus::Status::connection));
    if let Some(status) = &status
        && let Err(e) = bus::pictures::start(
            &status.connection(),
            Camera {
                hyprland: desktop.hyprland().clone(),
                own: desktop.own().clone(),
                chats: chats.clone(),
                locked: desktop.locked().clone(),
            },
        )
    {
        eprintln!("skyarchd: applications get no pictures of the screen: {e}");
    }
    if let Some(status) = &status
        && let Err(e) = bus::overview::start(
            &status.connection(),
            Lens::new(desktop.hyprland().clone(), desktop.locked().clone()),
        )
    {
        eprintln!("skyarchd: the map of all workspaces has no pictures: {e}");
    }
    if let Some(status) = &status
        && let Err(e) = bus::screenshots::start(
            &status.connection(),
            Screens::new(desktop.hyprland().clone(), desktop.locked().clone()),
        )
    {
        eprintln!("skyarchd: no screenshots can be taken with the keys: {e}");
    }
    if let Some(status) = &status {
        let updates = bus::updates::start(&status.connection(), desktop.hyprland());
        if let Err(e) = &updates {
            eprintln!("skyarchd: nothing can be updated from the settings: {e}");
        }
        desktop.settings_mut().reach_through(settings::Hands {
            night,
            displays,
            voice: status.voice().clone(),
            updates: updates.ok(),
            bus: status.connection(),
        });
        desktop.settings_mut().tell(status.setting_changed());
        desktop.tell_pointed(status.pointed());
    }
    // Without the bus nobody could answer: what needs approval is then not done.
    let agent = Agent::start(
        chats.clone(),
        status.is_some().then_some(approvals),
        questions,
    );
    agent.models().are_the_daemons();
    if let Some(status) = &status {
        let status = status.clone();
        let (awake, all) = (away::Awake::start(), Arc::downgrade(&chats));
        chats.tell(Box::new(move |json| {
            status.chats_changed(json);
            status.voice().settle_guard();
            if let Some(chats) = all.upgrade() {
                awake.working(chats.working());
            }
        }));
    }
    if let Some(status) = &status {
        status.voice().is_on(desktop.hyprland().clone());
        let display = desktop.hyprland().wayland_display().map(str::to_owned);
        if let Err(e) = voice::hearing::follow_keys(status.voice(), display.as_deref()) {
            eprintln!("skyarchd: the keys to talk can't be followed: {e}");
        }
        if let Err(e) = voice::hearing::follow_lock(status.voice(), display) {
            eprintln!("skyarchd: the lock screen can't be followed: {e}");
        }
    }
    desktop.tell_claims(chats.clone());
    let hyprland = desktop.hyprland().clone();
    let locks = desktop.locked().changes();
    let locked = desktop.locked().clone();
    let seat = Arc::new(Seat::new(Held {
        desktop,
        agent,
        audit,
    }));
    agent::follow_person(seat.clone(), hyprland.clone());
    granted::start(
        seat.clone(),
        chats.clone(),
        status.clone(),
        hyprland.clone(),
    );
    agent::follow_unlocks(seat.clone(), locks);
    if let Some(status) = &status
        && let Err(e) = coders::start(&status.connection(), &hyprland, &locked)
    {
        eprintln!("skyarchd: the bar doesn't show how developer agents stand: {e}");
    }
    harness::clean_up();
    develop::remember();
    skills::sort_old();
    skills::tidy();
    skyarch_skills::links::keep();
    let harnesses = harness::processes();
    loop {
        // Frames are kept while nothing else holds or wants the desktop; a request waiting for
        // it gets it within a pump. The thread never waits for the seat here: it has requests to
        // start meanwhile.
        let wait = match seat.try_take() {
            Some(mut held) if held.desktop.has_screens() => {
                if let Err(e) = held.desktop.pump(Instant::now() + PUMP) {
                    fatal(&e);
                }
                Duration::ZERO
            }
            Some(_) => PUMP * 10,
            None => PUMP,
        };
        let first = if wait.is_zero() {
            queue.try_recv().ok()
        } else {
            match queue.recv_timeout(wait) {
                Ok(job) => Some(job),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        for job in first
            .into_iter()
            .chain(std::iter::from_fn(|| queue.try_recv().ok()))
        {
            match &job.request.call {
                // A request in words runs on its own thread, taking turns at the desktop.
                Call::Ask { .. } => {
                    let (seat, harnesses) = (seat.clone(), harnesses.clone());
                    let status = status.clone();
                    let (chats, hyprland) = (chats.clone(), hyprland.clone());
                    let (running, asked) = (chats.clone(), job.asked);
                    let (jobs, after) = (jobs.clone(), jobs.clone());
                    let spawned = thread::Builder::new()
                        .name("request".into())
                        .spawn(move || {
                            let status = status.as_ref();
                            request(&seat, &harnesses, &chats, &hyprland, status, &jobs, job);
                        });
                    if let Err(e) = spawned {
                        eprintln!("skyarchd: could not start a request: {e}");
                        if let Some(asked) = asked {
                            running.drop_queued(asked);
                            go_on(&running, &after, asked);
                        }
                    }
                }
                // Other calls are short, but may wait for a request that holds the seat: on a
                // thread of their own too, so this one goes on starting requests.
                _ => {
                    let (seat, status) = (seat.clone(), status.clone());
                    let spawned = thread::Builder::new()
                        .name("call".into())
                        .spawn(move || handle(&mut seat.take(None), status.as_ref(), job));
                    if let Err(e) = spawned {
                        eprintln!("skyarchd: could not start a call: {e}");
                    }
                }
            }
        }
        // Tool calls outside a harness's request: a developer's MCP client.
        while let Ok(job) = tools.try_recv() {
            let seat = seat.clone();
            let spawned = thread::Builder::new().name("tool".into()).spawn(move || {
                mcp::serve(&mut seat.take(None), job, None);
            });
            if let Err(e) = spawned {
                eprintln!("skyarchd: could not start a tool call: {e}");
            }
        }
    }
}

/// Finds Hyprland, waiting for it a while, and connects to its display.
fn connect() -> Result<Desktop, Error> {
    let deadline = Instant::now() + HYPRLAND_WAIT;
    let hyprland = loop {
        match Instance::find() {
            Ok(instance) => break instance,
            Err(e) if Instant::now() >= deadline => return Err(e.into()),
            Err(_) => thread::sleep(Duration::from_millis(250)),
        }
    };
    Desktop::connect(hyprland)
}

/// A request in words, on its own thread: told on the bus as it goes, recorded in the audit log,
/// and listed among the chats at once, waiting for the seat if another request holds it.
fn request(
    seat: &Seat,
    harnesses: &Harnesses,
    chats: &Chats,
    hyprland: &Instance,
    status: Option<&bus::Status>,
    jobs: &Sender<Job>,
    job: Job,
) {
    let request = job.request;
    let Call::Ask { text, skill } = &request.call else {
        unreachable!("only requests in words run on their own thread");
    };
    let asked = job.asked.unwrap_or_else(numbers::next);
    if let Some(chat) = &job.chat {
        chats.messages.begins(asked, chat, &job.choice);
    }
    if let Some(status) = status {
        status.started(asked, text, &request.actor);
        status.set("acting", text);
    }
    if let Some(status) = status {
        if request.actor == "voice" {
            status.voice().was_spoken(asked);
        }
        if status.voice().will_say(asked) {
            chats.read_aloud(asked);
        }
    }
    let place = job.place.unwrap_or_else(|| Place::now(hyprland));
    chats.begin(
        asked,
        job.chat.as_deref(),
        place
            .workspace
            .as_ref()
            .map_or((0, ""), |w| (w.id, w.name.as_str())),
        text,
    );
    let mut route = route::route(job.chat.as_deref(), job.choice.clone());
    // The workflow that its time, a command or its phrase starts.
    let alone = chats.called_in(asked).is_empty() && job.attached.is_empty();
    let said = || skills::said_alone(text).filter(|_| alone);
    if let Some(skill) = skill
        .clone()
        .or_else(said)
        .as_ref()
        .map(std::slice::from_ref)
    {
        chats.calls(asked, skill);
        if let Err(why) = skills::may_call(skill) {
            route = Err(why);
        }
    }
    if let Ok(route) = &route {
        let (agent, model, effort) = route.who();
        chats.answers(asked, agent, model, effort);
    }
    let watch = |step: &Value| {
        if let Some(status) = status {
            status.step(asked, &chats.step_without(asked, step));
        }
    };
    // What its paid model requests cost counts for its chat.
    meter::in_chat(job.chat.as_deref());
    let started = Instant::now();
    let id = {
        let mut held = seat.take(Some(asked));
        match held
            .audit
            .begin(&request.actor, &job.peer, &request.call, None)
        {
            Ok(id) => {
                // The number it is stopped by, and has on the bus.
                let number = serde_json::json!({ "request": asked });
                if let Err(e) = held.audit.note(&id, "number", number) {
                    fatal(&format!("cannot write the audit log: {e}").into());
                }
                if !job.attached.is_empty() {
                    let kinds: Vec<Value> = job.attached.iter().map(Attachment::record).collect();
                    let kinds = json!({ "attached": kinds });
                    if let Err(e) = held.audit.note(&id, "attached", kinds) {
                        fatal(&format!("cannot write the audit log: {e}").into());
                    }
                }
                let called = chats.called_in(asked);
                if !called.is_empty()
                    && let Err(e) = held.audit.note(&id, "skills", json!({ "called": called }))
                {
                    fatal(&format!("cannot write the audit log: {e}").into());
                }
                id
            }
            Err(e) => fatal(&format!("cannot write the audit log: {e}").into()),
        }
    };
    let carry_out = || {
        answer(
            seat,
            harnesses,
            chats,
            asked,
            &id,
            &job.peer,
            job.chat.as_deref(),
            route,
            text,
            &job.attached,
            place.window.as_ref(),
            &watch,
        )
    };
    // A fault in it ends this request, and neither leaves its chat running for ever nor whoever
    // waits for the reply. The seat goes on after a panic as it does for any thread's.
    let outcome = catch_unwind(AssertUnwindSafe(carry_out))
        .unwrap_or_else(|_| Err("it stopped at a fault of skyarch's own (see the log)".into()));
    // What went into a password field stays out of all that is told of it.
    let outcome = chats.outcome_without(asked, outcome);
    {
        let mut held = seat.take(Some(asked));
        if let Some(chat) = &job.chat {
            let all = messages::with_added(
                &mentioned(text, &job.attached),
                &chats.messages.read_in(asked),
            );
            held.agent.remember(chat, &all, &outcome);
        }
        let ended = outcome.as_ref().map(|_| ()).map_err(Stopped::clone);
        if let Err(e) = held.audit.end(&id, ended, started.elapsed()) {
            fatal(&format!("cannot write the audit log: {e}").into());
        }
    }
    if let Some(status) = status {
        let chat = job.chat.as_deref();
        // What was added asks for something, too, and may name a secret.
        let all = messages::with_added(text, &chats.messages.read_in(asked));
        status.voice().answered(asked, chat, &all, &outcome);
    }
    chats.finish(asked, &outcome);
    if let Some(status) = status {
        status.finished(asked, &outcome);
        // The shell shows one goal: another chat's, while one still runs.
        match chats.snapshot().iter().rev().find(|c| c.state.running()) {
            Some(other) => status.set("acting", &other.goal),
            None => status.set("idle", ""),
        }
    }
    let reply = match outcome {
        Ok(result) => Reply::ok(request.id, result),
        Err(stopped) => Reply::error(request.id, stopped),
    };
    let _ = job.reply.send(reply);
    go_on(chats, jobs, asked);
}

/// Request `asked` ended, or couldn't begin: the message that waits in its chat is the next request.
fn go_on(chats: &Chats, jobs: &Sender<Job>, asked: u32) {
    let over = chats.messages.over(asked);
    chats.messages.unsent(over.unsent);
    if let Some(next) = over.next
        && !server::ask(jobs, chats, next)
    {
        eprintln!("skyarchd: a message that waited wasn't sent: the daemon is stopping");
    }
}

/// Carries out request `asked` (audit ID `id`) in words: the grammar what it can, without a model,
/// then whoever answers in its chat ([`route`]) the rest, and nobody else. What it typed that stands
/// unentered in a terminal is told at the end.
#[allow(clippy::too_many_arguments)]
fn answer(
    seat: &Seat,
    harnesses: &Harnesses,
    chats: &Chats,
    asked: u32,
    id: &str,
    peer: &Peer,
    chat: Option<&str>,
    route: Result<Route, String>,
    text: &str,
    attached: &[Attachment],
    in_front: Option<&Window>,
    watch: &dyn Fn(&Value),
) -> Result<Value, Stopped> {
    // The person's stop may have come before it began.
    if chats.stopping(asked) {
        return Err(Stopped::by_person());
    }
    // The harness processes of conversations that now pick another agent stop.
    harnesses.prune();
    seat.take(Some(asked))
        .desktop
        .begin_request(asked, chat, text, in_front)
        .map_err(|e| e.to_string())?;
    // However it ends: windows it held would stay closed to the other chats.
    let _ending = seat.at_end(asked, |held, asked| {
        agent::close_menus(held, asked);
        held.desktop.end_request(asked);
        let stopped = held.agent.running().stopping(asked);
        startup::ask_left_after(
            stopped,
            held.agent.approvals().cloned(),
            held.desktop.hyprland(),
        );
    });
    let mut outcome = carry_out(
        seat, harnesses, chats, route, asked, id, peer, chat, text, attached, watch,
    );
    if outcome.is_ok() {
        agent::went_through(&mut seat.take(Some(asked)), asked, text);
    }
    // One that is stopped ends at once, and what it left is looked at after it.
    match chats.stopping(asked) {
        true => outcome = outcome.map_err(|e| e.or_by_person(true)),
        false => startup::wait_for_saves(),
    }
    let left = agent::left_on_lines(&seat.take(Some(asked)).desktop, chats);
    if let Some(left) = left {
        let step = serde_json::json!({ "stopped": left });
        watch(&step);
        let steps = outcome.as_mut().ok().and_then(|r| r.get_mut("steps"));
        if let Some(steps) = steps.and_then(Value::as_array_mut) {
            steps.push(step);
        }
    }
    outcome
}

/// [`answer`], but for how it begins and ends.
#[allow(clippy::too_many_arguments)]
fn carry_out(
    seat: &Seat,
    harnesses: &Harnesses,
    chats: &Chats,
    route: Result<Route, String>,
    asked: u32,
    id: &str,
    peer: &Peer,
    chat: Option<&str>,
    text: &str,
    attached: &[Attachment],
    watch: &dyn Fn(&Value),
) -> Result<Value, Stopped> {
    let calls_skills = !chats.called_in(asked).is_empty();
    let rest = if attached.is_empty() && !calls_skills {
        let mut held = seat.take(Some(asked));
        chats.state(asked, State::Acting);
        match agent::by_grammar(&mut held, peer, id, text, watch)? {
            Grammar::Done(result) => return Ok(result),
            Grammar::Rest(rest) => rest,
        }
    } else {
        // The grammar knows only words: neither what is attached, which may be what they are about, nor a skill.
        Rest::whole(text)
    };
    let why = rest.why.clone();
    let outcome = match route {
        Ok(Route::Harness(choice)) => harness::ask(
            seat, harnesses, &choice, asked, id, chat, text, attached, rest, watch,
        ),
        Ok(Route::Own(own)) => {
            let mut held = seat.take(Some(asked));
            agent::ask(&mut held, own, peer, id, chat, text, attached, rest, watch)
        }
        Err(e) => Err(e.into()),
    };
    // Nobody could go on: what stopped the grammar is half of the reason.
    outcome.map_err(|stopped| match why {
        Some(why) if stopped.state == State::Failed => Stopped {
            why: format!("{} (before that: {why})", stopped.why),
            ..stopped
        },
        _ => stopped,
    })
}

/// A call that isn't a request in words, carried out on the desktop thread.
fn handle(held: &mut Taken<'_>, status: Option<&bus::Status>, job: Job) {
    let request = job.request;
    // What the shell shows while a direct action runs.
    let acting = matches!(request.call, Call::Act { .. });
    if let (Some(status), Call::Act { action }) = (status, &request.call) {
        status.set("acting", action.name());
    }
    let peer = &job.peer;
    let outcome = audited(
        held,
        &request.actor,
        peer,
        &request.call,
        None,
        |held, id| {
            let Held {
                desktop,
                agent,
                audit,
            } = &mut **held;
            match &request.call {
                Call::Ask { .. } => unreachable!("requests in words run on their own thread"),
                // A direct action is judged and recorded, and carried out: the program that asked
                // could fake the input itself (policy.rs).
                call @ Call::Act { action } => {
                    let verdict = agent.judge(desktop, &Apps::load(), action, None);
                    audit
                        .note(id, "policy", verdict.record())
                        .map_err(|e| format!("cannot write the audit log: {e}"))?;
                    let mut result = desktop.handle(call).map_err(|e| e.to_string())?;
                    if let Some(result) = result.as_object_mut() {
                        result.insert("policy".into(), verdict.record());
                    }
                    Ok(result)
                }
                // What the agent would be told besides the screen: for testing the context.
                Call::Context { text } => {
                    Ok(agent::prepare(desktop, agent, &Apps::load(), text).record())
                }
                Call::Skill { skill, on } => skills::turn(held, id, skill, *on, &job.left),
                Call::OwnBuild { build } => builds::choose(held, id, build, peer.pid, &job.left),
                Call::Observe => mcp::observe(desktop, agent).map_err(Stopped::from),
                Call::Lookup { what, query } => {
                    let held = agent::ready_to_look_up(held, what);
                    let Held { desktop, agent, .. } = &mut **held;
                    agent::look_up(desktop, agent, &Apps::load(), what, query)
                        .map(|lines| serde_json::json!({ "lines": lines }))
                        .map_err(Stopped::from)
                }
                // One an agent takes doesn't show the chats; the person's own does.
                call @ Call::Screenshot { .. } if mcp::by_agent(peer, desktop) => desktop
                    .screenshot_for_agent(call)
                    .map_err(|e| e.to_string().into()),
                call => desktop.handle(call).map_err(|e| e.to_string().into()),
            }
        },
    );
    if let Some(status) = status.filter(|_| acting) {
        let running = held.agent.running().snapshot();
        match running.iter().rev().find(|c| c.state.running()) {
            Some(other) => status.set("acting", &other.goal),
            None => status.set("idle", ""),
        }
    }
    let reply = match outcome {
        Ok(result) => Reply::ok(request.id, result),
        Err(stopped) => Reply::error(request.id, stopped),
    };
    let _ = job.reply.send(reply);
}

/// Runs `f` between a `begin` and an `end` audit record. An action that can't be audited must
/// not happen: the daemon stops rather than act unrecorded.
/// `f` may let go of the seat meanwhile (an approval), and has it again when it returns.
pub(crate) fn audited<'a>(
    held: &mut Taken<'a>,
    actor: &str,
    peer: &Peer,
    call: &Call,
    parent: Option<&str>,
    f: impl FnOnce(&mut Taken<'a>, &str) -> Result<Value, Stopped>,
) -> Result<Value, Stopped> {
    let started = Instant::now();
    let id = match held.audit.begin(actor, peer, call, parent) {
        Ok(id) => id,
        Err(e) => fatal(&format!("cannot write the audit log: {e}").into()),
    };
    let outcome = f(held, &id).map_err(|e| {
        // What installs or runs something says itself how far it came.
        let waits = match call {
            Call::Act { action } => agent::waits_for_desktop(action),
            call => matches!(call, Call::Observe),
        };
        let stopping = (held.desktop.serving()).filter(|_| waits);
        e.or_by_person(stopping.is_some_and(|asked| held.agent.running().stopping(asked)))
    });
    let ended = outcome.as_ref().map(|_| ()).map_err(Stopped::clone);
    if let Err(e) = held.audit.end(&id, ended, started.elapsed()) {
        fatal(&format!("cannot write the audit log: {e}").into());
    }
    outcome
}

/// The desktop is gone (Hyprland exited) or the daemon can't go on: exit, and let systemd decide
/// whether to start again.
fn fatal(error: &Error) -> ! {
    eprintln!("skyarchd: {error}");
    skyarch_voice::exit(1)
}
