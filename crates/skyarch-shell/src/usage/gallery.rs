//! A window with every way the agents' usage can look, drawn by the shell's own widgets from
//! made-up readings: no account, daemon or bus is needed. To look at it, on the desktop:
//!
//! `cargo test -p skyarch-shell --release -- --ignored --nocapture usage_gallery`
//!
//! It ends when the window is closed. The button at the top switches between dark and light.
//!
//! With `GALLERY_PNG=folder` it draws everything there as pictures instead, in both schemes, with
//! the pickers open, and approvals as their card over the windows and
//! their chat show them, and the progress of requests of different agents and how they end, in the
//! progress window and in their chat. That needs no desktop: any display will do,
//! such as `gtk4-broadwayd :5` with `GDK_BACKEND=broadway BROADWAY_DISPLAY=:5`. Take the session
//! bus away too (`DBUS_SESSION_BUS_ADDRESS=unix:path=/none`), so it can't reach the daemon.

use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{Label, Orientation, gio, glib};
use serde_json::{Value, json};
use skyarch_ui::Theme;
use skyarch_ui::picture::{draw, find, lay_out, settle, wait};

use super::widget::UsageList;
use super::{Usage, Warned, account_view, now, spend_view};
use crate::approval::{ARM, Prompt};
use crate::conversation::{Chat, ChatView, ModelChip, Progress};
use crate::picture::Pictures;
use crate::question::Asker;
use crate::runs::nth;
use crate::watch::{
    Agent, AgentModel, AgentOption, Answering, Approval, Asked, Choice, Fact, ModelOption, Offer,
    Question, Update, Wanted,
};

const MIN: i64 = 60;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;

/// The entries of the daemon's `Limits` to show, each with what it is an example of.
fn states(now: i64) -> Vec<(&'static str, Value)> {
    let window = |id: &str, label: &str, percent: f64, state: &str, resets: i64| {
        json!({ "id": id, "label": label, "used_percent": percent, "state": state,
            "resets_at": now + resets, "read_at": now - 3 * MIN })
    };
    let plan = |limits: Value| {
        let tightest = limits[0]["id"].clone();
        json!({ "billing": "subscription", "read_at": now - 3 * MIN, "tightest": tightest,
            "limits": limits })
    };
    let five = window("5h", "5 hours", 26.0, "ok", 2 * HOUR + 10 * MIN);
    let weekly = window("7d", "Weekly", 33.0, "ok", 3 * DAY + 4 * HOUR);
    vec![
        ("5 hours only", plan(json!([five]))),
        ("Weekly only", plan(json!([weekly]))),
        (
            "5 hours, weekly, and weekly for a model",
            plan(json!([
                weekly,
                five,
                window("7d_m", "Weekly (Fable)", 0.4, "ok", 3 * DAY)
            ])),
        ),
        (
            "Near and reached",
            plan(json!([
                window("5h", "5 hours", 100.0, "reached", 40 * MIN),
                window("7d", "Weekly", 86.0, "near", 2 * DAY)
            ])),
        ),
        (
            "A long name, and a kind of limit not known",
            plan(json!([
                { "id": "new", "label": "Self serve business usage based (Some long model name 5.5)",
                  "used": 40, "max": 100, "unit": "requests", "state": "ok", "read_at": now },
                { "id": "odd", "label": "Odd", "read_at": now }
            ])),
        ),
        (
            "Extra usage in money, credits, no maximum",
            plan(json!([
                window("5h", "5 hours", 100.0, "reached", 40 * MIN),
                { "id": "x", "label": "Extra usage", "used": 41.5, "max": 50, "unit": "USD",
                  "used_percent": 83, "state": "near", "beyond_plan": true, "read_at": now },
                { "id": "c", "label": "Credits", "left": 12.5, "unit": "credits", "state": "ok",
                  "beyond_plan": true, "read_at": now },
                { "id": "u", "label": "Spending cap", "unlimited": true, "used": 4,
                  "unit": "USD", "beyond_plan": true, "read_at": now }
            ])),
        ),
        (
            "Reset since it was read",
            plan(
                json!([{ "id": "5h", "label": "5 hours", "state": "unknown", "has_reset": true,
                "read_at": now - 6 * MIN }]),
            ),
        ),
        (
            "Read long ago, and the last reading failed",
            json!({ "billing": "subscription", "read_at": now - 5 * HOUR, "tightest": "7d",
                "error": "Claude Code couldn't read its usage limits",
                "limits": [{ "id": "7d", "label": "Weekly", "used_percent": 61, "state": "ok",
                    "resets_at": now + DAY, "read_at": now - 5 * HOUR }] }),
        ),
        ("Never read", json!({ "billing": "unknown", "limits": [] })),
        (
            "Being read for the first time",
            json!({ "billing": "unknown", "reading": true, "limits": [] }),
        ),
        ("A plan without limits", plan(json!([]))),
        (
            "Paid by use",
            json!({ "billing": "pay-per-use", "read_at": now, "limits": [] }),
        ),
    ]
}

/// The daemon's `Spend`: `models` as every total, and the chat's.
fn spend(models: Value) -> Value {
    json!({ "since": "2026-11-11", "today": { "models": models }, "month": { "models": models },
        "all": { "models": models },
        "chats": [{ "chat": "gallery", "usd": 0.42, "estimated": true, "unpriced": false }] })
}

fn usage(account: &Value, spend: &Value) -> Usage {
    let mut account = account.clone();
    account["agent"] = json!("claude-code");
    account["name"] = json!("Claude Code");
    Usage::parse(&json!([account]).to_string(), &spend.to_string())
}

/// What the daemon would list: an agent on a plan, and skyarch's own with a hosted model.
pub fn agents() -> Agent {
    let option = |id: &str, name: &str, model: &str| AgentOption {
        id: id.into(),
        name: name.into(),
        installed: true,
        signed_in: Some(true),
        models: vec![AgentModel {
            id: model.into(),
            name: model.into(),
            efforts: ["low", "medium", "high", "xhigh", "max"]
                .map(str::to_owned)
                .to_vec(),
            default: true,
            ..AgentModel::default()
        }],
        ..AgentOption::default()
    };
    Agent {
        running: true,
        models: vec![ModelOption {
            name: "anthropic/opus".into(),
            server: "anthropic".into(),
            remote: true,
            vision: true,
        }],
        agents: vec![
            option("skyarch", "skyarch", "anthropic/opus"),
            AgentOption {
                // One with its slider, the other on Auto.
                default_effort: Some("high".into()),
                ..option("claude-code", "Claude Code", "opus")
            },
        ],
        default_agent: "claude-code".into(),
        ..Agent::default()
    }
}

fn section(page: &gtk::Box, title: &str) -> gtk::Box {
    let label = Label::new(Some(title));
    label.add_css_class("ui-heading");
    label.set_xalign(0.0);
    label.set_wrap(true);
    page.append(&label);
    let row = gtk::Box::new(Orientation::Vertical, 8);
    row.add_css_class("ui-row");
    row.add_css_class("ui-card");
    page.append(&row);
    row
}

/// A chat with the picker as its header has it.
fn chat(usage: &Usage, agent: &str, keep: &mut Vec<(ModelChip, Rc<ChatView>)>) -> gtk::Box {
    let root = gtk::Box::new(Orientation::Vertical, 8);
    root.add_css_class("conversation");
    let chat = Chat::new("gallery".into(), "1".into());
    chat.set_choice(Some(Choice {
        agent: agent.into(),
        // One picker with its slider, the other on Auto.
        effort: (agent == "claude-code").then(|| "high".into()),
        ..Choice::default()
    }));
    chat.asked("open the arch wiki");
    chat.started(nth(1), "open the arch wiki", "bus");
    chat.step(nth(1), &json!({ "answer": "It's open." }));
    chat.finished(nth(1), true, "{}");
    if agent == "claude-code" {
        let account = usage.account(agent).expect("an account");
        for warning in Warned::default().take(account, now(), super::moment) {
            chat.warn(&warning);
        }
    }
    let chip = ModelChip::new();
    chip.show(&agents());
    chip.show_chat(&chat);
    chip.show_usage(usage);
    chip.root().set_halign(gtk::Align::Start);
    root.append(chip.root());
    let view = ChatView::new(Box::new(|_, _, _, _| {}), None);
    view.show_chat(&chat);
    view.root().set_size_request(-1, 300);
    root.append(view.root());
    keep.push((chip, view));
    root
}

/// A gallery window `width` wide, its page, and what its chats need kept.
struct Gallery {
    window: gtk::Window,
    page: gtk::Box,
    chats: Vec<(ModelChip, Rc<ChatView>)>,
}

impl Gallery {
    fn new(width: i32) -> Gallery {
        let now = now();
        let window = gtk::Window::new();
        window.set_title(Some("Usage gallery"));
        // The chats take their colours from the window they are in, too.
        window.add_css_class("ui-window");
        window.add_css_class("conversation-host");
        window.set_default_size(width, 900);
        let page = gtk::Box::new(Orientation::Vertical, 12);
        page.add_css_class("ui-column");
        page.set_margin_start(20);
        page.set_margin_end(20);

        let states = states(now);
        for (title, account) in &states {
            let list = UsageList::new();
            let usage = usage(account, &json!({}));
            let account = usage.account("claude-code").expect("an account");
            list.show(account_view(account, Some(true), now), None);
            section(&page, title).append(list.root());
        }
        let [priced, some, unknown, reported] = spends();
        for (title, models) in [
            ("Spent, computed from list prices", &priced),
            ("Spent, some at an unknown price", &some),
            ("Spent, at an unknown price only", &unknown),
            ("Spent, as the provider reports it", &reported),
        ] {
            let list = UsageList::new();
            let spend = usage(&json!({}), &spend(models.clone())).spend;
            list.show(None, spend_view(&spend, "skyarch"));
            section(&page, title).append(list.root());
        }

        let mut chats = Vec::new();
        let spent = spend(some);
        for (title, state, agent) in [
            (
                "A chat and its picker: a limit reached, another near",
                3,
                "claude-code",
            ),
            ("The picker: a limit with room left", 2, "claude-code"),
            ("The picker: never read, so no line", 8, "claude-code"),
            ("The picker: paid by use", 0, "skyarch"),
        ] {
            let usage = usage(&states[state].1, &spent);
            section(&page, title).append(&chat(&usage, agent, &mut chats));
        }

        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_hscrollbar_policy(gtk::PolicyType::Never);
        scrolled.set_child(Some(&page));
        window.set_child(Some(&scrolled));
        Gallery {
            window,
            page,
            chats,
        }
    }
}

/// The spend of a priced model, of that and one of unknown price, of the latter alone, and as a
/// provider reports it.
fn spends() -> [Value; 4] {
    let priced = json!({ "agent": "skyarch", "provider": "anthropic", "model": "claude-opus-5-5",
        "usd": 4.0002, "estimated": true, "unpriced": false, "input": 1_200_000, "output": 30_000,
        "prices": { "source": "a page", "checked": "2026-12-21" } });
    let unknown = json!({ "agent": "skyarch", "provider": "office", "model": "a-model-of-our-own",
        "usd": null, "estimated": false, "unpriced": true, "input": 5_000, "output": 700 });
    let reported = json!({ "agent": "skyarch", "provider": "openrouter", "model": "some/model",
        "usd": 0.0042, "estimated": false, "unpriced": false, "input": 900, "output": 80 });
    [
        json!([priced]),
        json!([priced, unknown]),
        json!([unknown]),
        json!([reported]),
    ]
}

/// Approvals of every look: a command that is asked about again, a plain click, a text whose field
/// isn't known, an app to install, and a command that scrolls.
fn approvals() -> Vec<Approval> {
    let approval = |id, tier, action: &str, target: &str, why: &str, goal: &str| Approval {
        id: nth(id),
        tier,
        action: action.into(),
        target: target.into(),
        why: why.into(),
        detail: String::new(),
        facts: Vec::new(),
        script: String::new(),
        command: String::new(),
        wider: String::new(),
        again: String::new(),
        request: Some(nth(1)),
        workspace: "2".into(),
        goal: goal.into(),
        timed: false,
        practice: false,
    };
    let command = "it can run a command in a terminal";
    let long: Vec<String> = (1..=40)
        .map(|n| format!("rm -r ~/projects/old/build-{n} &&"))
        .collect();
    vec![
        Approval {
            detail: "$ rm -r ~/projects/old/build".into(),
            again: "the title of kitty is now “~/projects”, it was “~”".into(),
            ..approval(
                1,
                2,
                "Press Enter",
                "kitty",
                command,
                "clean up my old builds",
            )
        },
        approval(
            2,
            1,
            "Click",
            "button \"Send\" in org.gnome.Geary",
            "sending or submitting",
            "tell Anna that I'm late",
        ),
        approval(
            3,
            2,
            "Type 12 characters",
            "an unknown field in firefox",
            "it can't be told which field gets the text, and it may be a password field; the text \
             is added to what the field holds",
            "sign in to the wiki",
        ),
        Approval {
            facts: [
                ("source", false, "From Flathub, for you only, in a sandbox"),
                (
                    "source",
                    true,
                    "Adds Flathub (dl.flathub.org) to your sources of apps, where it isn't yet",
                ),
                ("verified", false, "Publisher verified by Flathub: gimp.org"),
                (
                    "publisher",
                    false,
                    "By “The GIMP team”, as the app says itself",
                ),
                (
                    "size",
                    false,
                    "Downloads 1.1 GB, with what it runs on, and takes 2.9 GB",
                ),
                ("access", true, "Can reach all your files"),
                ("access", false, "Uses the network; the graphics card"),
            ]
            .into_iter()
            .map(|(about, care, text)| Fact {
                about: about.into(),
                text: text.into(),
                care,
            })
            .collect(),
            ..approval(
                5,
                2,
                "Install GIMP",
                "org.gimp.GIMP",
                "installing software",
                "install gimp",
            )
        },
        Approval {
            facts: [
                (
                    "unverified",
                    true,
                    "skyarch hasn't checked it. Approve only if claude.ai is the site of who makes \
                     “Claude Code”",
                ),
                (
                    "source",
                    true,
                    "That address leads on to downloads.claude.ai, where the script comes from",
                ),
                (
                    "command",
                    false,
                    "Runs curl -fsSL https://claude.ai/install.sh | bash",
                ),
                (
                    "access",
                    false,
                    "Runs as you, not as the administrator: it can reach your files, and nothing that \
                     needs sudo",
                ),
                (
                    "script",
                    false,
                    "skyarch has fetched it already, and runs just that copy: 62 lines",
                ),
            ]
            .into_iter()
            .map(|(about, care, text)| Fact {
                about: about.into(),
                text: text.into(),
                care,
            })
            .collect(),
            script: "#!/bin/bash\nset -e\n\n# Where it goes\nDOWNLOADS=\"$HOME/.claude/downloads\"\n\
                     mkdir -p \"$DOWNLOADS\"\n\n"
                .to_owned()
                + &"curl -fsSL -o \"$DOWNLOADS/claude\" \"$BUCKET/$version/$platform/claude\"\n"
                    .repeat(55),
            ..approval(
                7,
                2,
                "Install “Claude Code” with a script from claude.ai",
                "",
                "installing software with its vendor's script, which skyarch hasn't checked",
                "install claude code",
            )
        },
        Approval {
            detail: format!("$ {} true", long.join(" ")),
            ..approval(
                4,
                2,
                "Press Enter",
                "kitty",
                command,
                "clean up my old builds",
            )
        },
    ]
}

/// Questions of every look: choices of which one goes, several with a field, a field alone, and a long
/// one of many choices.
fn questions() -> Asked {
    let offer = |(label, about): &(&str, &str)| Offer {
        label: (*label).into(),
        about: (*about).into(),
    };
    let question = |heading: &str, question: &str, choices: &[(&str, &str)]| Question {
        question: question.into(),
        heading: heading.into(),
        choices: choices.iter().map(offer).collect(),
        several: false,
        text: false,
    };
    let many: Vec<String> = (1..=10)
        .map(|n| format!("~/Pictures/Holidays/2026 Lapland, day {n}, morning and evening"))
        .collect();
    let many: Vec<(&str, &str)> = many.iter().map(|m| (&**m, "24 pictures, 310 MB")).collect();
    Asked {
        id: nth(1),
        request: Some(nth(1)),
        workspace: "2".into(),
        goal: "make a poster for the street party".into(),
        questions: vec![
            question(
                "Size",
                "Which size should the poster have?",
                &[("A3", "Fits most notice boards"), ("A2", "Has to go to a print shop")],
            ),
            Question {
                several: true,
                text: true,
                ..question(
                    "Contents",
                    "What should be on it?",
                    &[("Date and place", ""), ("A map", ""), ("<b>The programme</b>", "")],
                )
            },
            Question {
                text: true,
                ..question("", "What is the party called?", &[])
            },
            Question {
                several: true,
                text: true,
                question: "Which of these folders have the pictures you would like to have on it? They are all \
                           on this computer, and the poster has room for about six of them."
                    .into(),
                ..question("Pictures", "", &many)
            },
        ],
    }
}

/// Each question as its card, on a screen with room and on a small one.
fn draw_questions(app: &gtk::Application, scheme: &str, folder: &Path) {
    draw_asked(app, scheme, folder, "question", &questions());
    // The daemon's own (`go_on_question` in skyarchd).
    let choice = |label: &str| Offer {
        label: label.into(),
        about: String::new(),
    };
    let go_on = Question {
        question: "Codex has asked OpenAI 200 times for this, and each time may cost money. Go on?"
            .into(),
        heading: "Many requests".into(),
        choices: vec![choice("Go on"), choice("Stop")],
        ..Question::default()
    };
    let many = Asked {
        questions: vec![go_on],
        ..questions()
    };
    draw_asked(app, scheme, folder, "many-requests", &many);
}

fn draw_asked(app: &gtk::Application, scheme: &str, folder: &Path, called: &str, all: &Asked) {
    for at in 0..all.questions.len() {
        for (name, height) in [("", 1000), ("-small-screen", 420)] {
            let (updates, _taken) = async_channel::unbounded();
            let asker = Asker::on_screen(app, updates, move |_| Some((WIDTH, height)));
            asker.window().set_decorated(false);
            asker.show_workspace("2");
            asker.show(std::slice::from_ref(all));
            for _ in 0..at {
                press(&asker, "Next");
            }
            settle();
            lay_out(asker.window());
            let card = asker.window().child().expect("the card");
            draw(&card, scheme, folder, &format!("{called}{}{name}", at + 1));
            asker.window().destroy();
        }
    }
}

/// Presses the button of the card that says `text` and shows.
fn press(asker: &Asker, text: &str) {
    fn all(widget: &gtk::Widget, found: &mut Vec<gtk::Button>) {
        let mut child = widget.first_child();
        while let Some(widget) = child {
            found.extend(widget.downcast_ref::<gtk::Button>().cloned());
            all(&widget, found);
            child = widget.next_sibling();
        }
    }
    let says = |button: &gtk::Button| {
        let words = button.child().and_then(|inside| inside.last_child());
        words
            .and_downcast::<Label>()
            .is_some_and(|words| words.text() == text)
    };
    let mut buttons = Vec::new();
    all(asker.window().upcast_ref(), &mut buttons);
    let button = buttons.iter().find(|button| says(button));
    button.expect("the button").emit_clicked();
}

/// The agent's questions are no larger than their screen, also with large text, and nothing of the answers
/// is lost on the way. Needs a display.
#[test]
#[ignore = "needs a display"]
fn questions_fit_on_the_screen() {
    let _theme = start();
    let app = an_app();
    let settings = gtk::Settings::default().expect("a display");
    let usual = settings.gtk_xft_dpi();
    let mut wrong = Vec::new();
    for scale in [2, 3] {
        settings.set_gtk_xft_dpi(usual * scale / 2);
        for height in [420, 600, 1000] {
            let (updates, _taken) = async_channel::unbounded();
            let asker = Asker::on_screen(&app, updates, move |_| Some((WIDTH, height)));
            asker.window().set_decorated(false);
            asker.show_workspace("2");
            let all = questions();
            asker.show(std::slice::from_ref(&all));
            for at in 0..all.questions.len() {
                wait(100);
                lay_out(asker.window());
                let window: &gtk::Widget = asker.window().upcast_ref();
                let actions = find(window, "actions").expect("the buttons");
                let bounds = actions.compute_bounds(window).expect("their place");
                let ends = (bounds.y() + bounds.height()).ceil() as i32;
                if !actions.is_mapped() || ends > height || window.width() > WIDTH {
                    wrong.push(format!(
                        "question {} on {height}, text {scale}/2: the buttons end at {ends}, {} wide",
                        at + 1,
                        window.width()
                    ));
                }
                if at + 1 < all.questions.len() {
                    press(&asker, "Next");
                }
            }
            asker.window().destroy();
        }
    }
    settings.set_gtk_xft_dpi(usual);
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// `approval` as the chat it is for shows it, in a window of that `width` and `height`.
fn asking_chat(approval: &Approval, (width, height): (i32, i32)) -> (gtk::Window, Rc<ChatView>) {
    let chat = Chat::new("gallery".into(), "2".into());
    chat.asked(&approval.goal);
    chat.started(nth(1), &approval.goal, "bus");
    chat.show_approvals(std::slice::from_ref(approval));
    let view = ChatView::new(Box::new(|_, _, _, _| {}), None);
    view.show_chat(&chat);
    let root = gtk::Box::new(Orientation::Vertical, 8);
    root.add_css_class("conversation");
    view.root().set_vexpand(true);
    root.append(view.root());
    let window = gtk::Window::new();
    window.add_css_class("conversation-host");
    window.set_default_size(width, height);
    window.set_child(Some(&root));
    window.present();
    (window, view)
}

/// Requests at work, each with who answers it: skyarch's own agent, a model chosen, the agent's own
/// default before and after it has said what that is, words too long for the line, and an agent
/// that isn't listed.
fn at_work() -> [(&'static str, Answering, &'static str); 10] {
    let by = |agent: &str, model: Option<&str>, runs_on: Option<&str>| Answering {
        agent: agent.into(),
        model: model.map(str::to_owned),
        effort: None,
        runs_on: runs_on.map(str::to_owned),
    };
    let with = |effort: &str, by: Answering| Answering {
        effort: Some(effort.into()),
        ..by
    };
    let short = "open the arch wiki";
    let long = "find the cheapest train from London to Paris next Friday and put it in my calendar";
    [
        (
            "own",
            by("skyarch", None, Some("local/Qwen4-35B-A3B-Q4_K_M")),
            short,
        ),
        ("chosen", by("claude-code", Some("opus"), None), short),
        ("default", by("claude-code", None, None), short),
        (
            "default-told",
            by("claude-code", None, Some("claude-opus-5-5")),
            short,
        ),
        ("pi", by("pi", None, Some("xai/grok-5")), short),
        (
            "opencode",
            by("opencode", None, Some("openrouter/qwen/qwen4")),
            short,
        ),
        (
            "antigravity",
            by("antigravity", None, Some("gemini-4-hydrogen")),
            short,
        ),
        (
            "effort",
            with("medium", by("codex", Some("gpt-6-luna"), None)),
            short,
        ),
        // The effort stays whole.
        ("long", with("xhigh", by("codex", Some("long"), None)), long),
        ("unknown", by("gone", None, None), short),
    ]
}

/// The names of the agents in [`at_work`].
fn at_work_agents() -> Agent {
    let option = |id: &str, name: &str, model: &str, model_name: &str| AgentOption {
        id: id.into(),
        name: name.into(),
        models: vec![AgentModel {
            id: model.into(),
            name: model_name.into(),
            ..AgentModel::default()
        }],
        ..AgentOption::default()
    };
    let long = "A model of our own with a name that is far too long for it";
    let mut codex = option("codex", "Codex", "long", long);
    codex.models.push(AgentModel {
        id: "gpt-6-luna".into(),
        name: "gpt-6-luna".into(),
        ..AgentModel::default()
    });
    Agent {
        agents: vec![
            option("claude-code", "Claude Code", "opus", "Opus 5.5"),
            option("pi", "Pi", "xai/grok-5", "Grok 5"),
            option("opencode", "OpenCode", "openrouter/qwen/qwen4", "Qwen4"),
            option(
                "antigravity",
                "Antigravity",
                "gemini-4-hydrogen",
                "Gemini 4 Hydrogen",
            ),
            codex,
        ],
        ..Agent::default()
    }
}

/// The chip's picker with what it shows when it's opened, in a window that looks like its
/// popover: a display without a screen has no place for a popover itself.
fn open_picker(chip: &ModelChip) -> gtk::Window {
    let popover = chip.root().popover().expect("the picker");
    chip.root().popup();
    chip.root().popdown();
    out_of(&popover)
}

/// What is in `popover`, in a window of its own that looks like it.
pub fn out_of(popover: &gtk::Popover) -> gtk::Window {
    let rows = popover.child().expect("its rows");
    popover.set_child(gtk::Widget::NONE);
    let contents = gtk::Box::builder().css_name("contents").build();
    contents.append(&rows);
    let outside = gtk::Box::builder()
        .css_name("popover")
        .css_classes(popover.css_classes())
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .build();
    outside.append(&contents);
    let window = gtk::Window::new();
    window.add_css_class("conversation-host");
    window.set_child(Some(&outside));
    window.present();
    window
}

/// The gallery and the open pickers as pictures in `folder`.
fn draw_all(theme: &Theme, folder: &Path) {
    let app = gtk::Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).expect("an app");
    // Bars over the content fade away while nothing moves, and wouldn't be in the pictures.
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_overlay_scrolling(false);
    }
    for scheme in ["dark", "light"] {
        theme.scheme(scheme);
        for (name, width) in [("gallery", 520), ("narrow", 340)] {
            let gallery = Gallery::new(width);
            gallery.window.present();
            settle();
            lay_out(&gallery.page);
            draw(&gallery.page, scheme, folder, name);
            if name == "gallery" {
                for (n, (chip, _)) in gallery.chats.iter().enumerate() {
                    let picker = open_picker(chip);
                    settle();
                    let shown = picker.child().expect("the picker");
                    draw(&shown, scheme, folder, &format!("picker{n}"));
                    picker.destroy();
                }
            }
            gallery.window.destroy();
        }
        let (updates, _taken) = async_channel::unbounded();
        let pictures = Pictures::new(&app, updates);
        let wanted = |id, app: &str| Wanted {
            id,
            colour: false,
            app: app.into(),
        };
        pictures.show(vec![wanted(nth(1), "Firefox"), wanted(nth(2), "")]);
        settle();
        lay_out(pictures.window());
        let card = pictures.window().child().expect("the card");
        draw(&card, scheme, folder, "picture");
        pictures.window().destroy();
        for (name, answering, request) in at_work() {
            let chat = Chat::new("gallery".into(), "1".into());
            chat.started(nth(1), request, "bus");
            chat.show_answering(&[(nth(1), answering)].into());
            chat.step(nth(1), &json!({ "said": "Opened Firefox" }));
            let progress = Progress::new(&app);
            let exchange = chat.exchange(nth(1)).expect("the request");
            progress.show(&exchange, &at_work_agents());
            settle();
            lay_out(progress.window());
            let sheet = progress.window().child().expect("the sheet");
            draw(&sheet, scheme, folder, &format!("progress-{name}"));
            progress.window().destroy();
        }
        draw_standings(&app, scheme, folder);
        draw_questions(&app, scheme, folder);
        for approval in approvals() {
            let (prompt, _taken) = card_on(&app, (WIDTH, 1000));
            // With another one waiting behind it.
            let more = Approval {
                id: nth(9),
                ..approval.clone()
            };
            prompt.show(&[approval.clone(), more]);
            settle();
            let name = format!("approval{}", approval.id.number);
            lay_out(prompt.window());
            let card = prompt.window().child().expect("the card");
            draw(&card, scheme, folder, &name);
            if let Some(reads) = find(prompt.window().upcast_ref(), "reads")
                .and_downcast::<gtk::ToggleButton>()
                .filter(|_| !approval.script.is_empty())
            {
                reads.set_active(true);
                settle();
                lay_out(prompt.window());
                draw(&card, scheme, folder, &format!("{name}-script"));
            }
            prompt.window().destroy();
            // On a screen that is too small for it.
            let (prompt, _taken) = card_on(&app, (WIDTH, 420));
            prompt.show(std::slice::from_ref(&approval));
            settle();
            lay_out(prompt.window());
            let card = prompt.window().child().expect("the card");
            draw(&card, scheme, folder, &format!("{name}-small-screen"));
            prompt.window().destroy();
            for (kind, size) in [("chat", (420, 520)), ("small-chat", (340, 300))] {
                let (window, _view) = asking_chat(&approval, size);
                settle();
                let shown = window.child().expect("the chat");
                lay_out(&shown);
                draw(&shown, scheme, folder, &format!("{name}-{kind}"));
                window.destroy();
            }
        }
    }
}

/// How a request stands, in the progress window and in its chat: at work, also with less motion, and each
/// way it ends.
fn draw_standings(app: &gtk::Application, scheme: &str, folder: &Path) {
    let settings = gtk::Settings::default().expect("a display");
    let animated = settings.is_gtk_enable_animations();
    let [.., (_, answering, request), _, _] = at_work();
    for name in ["turning", "still", "done", "failed", "stopped"] {
        settings.set_gtk_enable_animations(name == "turning");
        let chat = Chat::new("gallery".into(), "1".into());
        // One before it, in the same minute.
        chat.started(nth(1), "close it again", "bus");
        chat.finished(nth(1), true, "{}");
        chat.started(nth(2), request, "bus");
        chat.show_answering(&[(nth(2), answering.clone())].into());
        chat.step(nth(2), &json!({ "said": "Opened Firefox" }));
        match name {
            "done" => chat.finished(nth(2), true, "{}"),
            "failed" => chat.finished(nth(2), false, "no model"),
            "stopped" => chat.declined(nth(2), "you asked it to stop"),
            _ => {}
        }
        let progress = Progress::new(app);
        let exchange = chat.exchange(nth(2)).expect("the request");
        progress.show(&exchange, &at_work_agents());
        settle();
        lay_out(progress.window());
        let sheet = progress.window().child().expect("the sheet");
        draw(&sheet, scheme, folder, &format!("standing-{name}"));
        progress.window().destroy();

        let view = ChatView::new(Box::new(|_, _, _, _| {}), None);
        view.show_chat(&chat);
        let window = gtk::Window::new();
        window.add_css_class("conversation-host");
        view.root().add_css_class("conversation");
        window.set_child(Some(view.root()));
        window.set_default_size(420, 320);
        window.present();
        settle();
        lay_out(view.root());
        draw(
            view.root(),
            scheme,
            folder,
            &format!("standing-{name}-chat"),
        );
        window.destroy();
    }
    settings.set_gtk_enable_animations(animated);
}

/// GTK on the display, with the shell's stylesheet.
pub fn start() -> Theme {
    gtk::init().expect("a display");
    skyarch_ui::picture::set_text_size();
    crate::dress()
}

/// Whether the command that `shown` has is cut. Fails if the line that says so isn't there then,
/// or is when it isn't.
fn cut(shown: &gtk::Widget, what: &str) -> bool {
    let command = find(shown, "command").and_downcast::<gtk::ScrolledWindow>();
    let bar = command.expect("a command").vadjustment();
    let cut = bar.upper() > bar.page_size() + 1.0;
    let line = find(shown, "more").expect("the line");
    let told = line.is_mapped() && line.height() > 0;
    assert_eq!(told, cut, "{what}: {} of {}", bar.page_size(), bar.upper());
    cut
}

/// The free heights of screens that the card is tried on, and their free width.
const HEIGHTS: [i32; 6] = [360, 420, 560, 720, 1000, 1160];
const WIDTH: i32 = 640;

/// A card on a screen whose free area is this wide and high, and what is sent from it.
fn card_on(
    app: &gtk::Application,
    area: (i32, i32),
) -> (Rc<Prompt>, async_channel::Receiver<Update>) {
    let (updates, taken) = async_channel::unbounded();
    let prompt = Prompt::on_screen(app, updates, move |_| Some(area));
    // As a layer window. Where there are none, it would get a title bar, and the card be below it.
    prompt.window().set_decorated(false);
    (prompt, taken)
}

/// What is wrong with the card as it is laid out on a screen `height` high.
fn wrong(prompt: &Prompt, height: i32) -> Vec<String> {
    let window: &gtk::Widget = prompt.window().upcast_ref();
    let mut wrong = Vec::new();
    let card = find(window, "approval-card").expect("the card");
    if !card.is_mapped() {
        let least = |class| {
            let part = find(&card, class).expect("a part of the card");
            part.measure(Orientation::Horizontal, -1).0
        };
        wrong.push(format!(
            "it says that it can't be shown: the card needs {} of {WIDTH}, its text {}, its buttons \
             {}; the window {} mapped",
            card.measure(Orientation::Horizontal, -1).0,
            least("upper"),
            least("actions"),
            if window.is_mapped() { "is" } else { "isn't" },
        ));
        return wrong;
    }
    if window.width() > WIDTH {
        wrong.push(format!("{} wide", window.width()));
    }
    let needs = window.measure(Orientation::Vertical, window.width()).0;
    if window.height() < needs {
        wrong.push(format!(
            "the window is {} high and needs {needs}",
            window.height()
        ));
    }
    // Where a widget ends, from the window's top.
    let end = |widget: &gtk::Widget| {
        let bounds = widget.compute_bounds(window).expect("its place");
        (bounds.y() + bounds.height()).ceil() as i32
    };
    for part in ["hint", "actions"] {
        let part_ends = end(&find(window, part).expect("a part of the card"));
        if part_ends > height {
            wrong.push(format!("`{part}` ends at {part_ends}"));
        }
    }
    if end(&card) > height {
        wrong.push(format!("the card ends at {}", end(&card)));
    }
    // All it says, with its margins: 24 of the lower one may be off the screen.
    let whole = card.measure(Orientation::Vertical, window.width()).1 - 24;
    let mut scrolls = false;
    for part in ["upper", "command"] {
        let Some(scroller) = find(window, part).and_downcast::<gtk::ScrolledWindow>() else {
            continue;
        };
        if !scroller.is_mapped() {
            continue;
        }
        let bar = scroller.vadjustment();
        let cut = bar.upper() > bar.page_size() + 1.0;
        scrolls |= cut;
        let line = scroller.next_sibling().expect("the line");
        let told = line.is_mapped() && line.height() > 0;
        if told != cut {
            wrong.push(format!("`{part}`: cut {cut}, said so {told}"));
        }
        if cut && whole <= height {
            let (shown, all) = (bar.page_size(), bar.upper());
            wrong.push(format!(
                "`{part}` shows {shown} of {all}, but there is room"
            ));
        }
    }
    if whole > height && !scrolls {
        wrong.push(format!("{whole} high, and nothing scrolls"));
    }
    wrong
}

/// Every approval of the gallery, and one with a long request and a long reason.
fn all_approvals() -> Vec<Approval> {
    let mut all = approvals();
    let mut long = all[0].clone();
    long.id = nth(6);
    long.goal =
        "find the cheapest train from London to Paris next Friday and book it for me".into();
    long.why = "it can run a command in a terminal, and what is typed there can change or delete \
                any of your files"
        .into();
    all.push(long);
    all
}

/// Two waiting: `approval`, and another behind it.
fn two(approval: &Approval) -> [Approval; 2] {
    let more = Approval {
        id: nth(9),
        ..approval.clone()
    };
    [approval.clone(), more]
}

fn an_app() -> gtk::Application {
    let app = gtk::Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).expect("an app");
    app
}

/// A new card for each approval, as GTK draws it by itself: nothing here lays it out. Needs a
/// display. `GALLERY_TEXT=200` has it with large text.
#[test]
#[ignore = "needs a display"]
fn a_new_card_shows_all_there_is_room_for() {
    let _theme = start();
    let app = an_app();
    let mut all_wrong = Vec::new();
    for height in HEIGHTS {
        for approval in all_approvals() {
            let (prompt, _taken) = card_on(&app, (WIDTH, height));
            prompt.show(&two(&approval));
            wait(400);
            let id = approval.id.number;
            let found = wrong(&prompt, height);
            all_wrong.extend(
                found
                    .iter()
                    .map(|w| format!("approval {id} on {height}: {w}")),
            );
            prompt.window().destroy();
        }
    }
    assert!(all_wrong.is_empty(), "\n{}", all_wrong.join("\n"));
}

/// One card for all, as on the desktop: the next approval takes the place of the last, an answer is
/// refused, and the text gets larger and smaller. Needs a display.
#[test]
#[ignore = "needs a display"]
fn the_card_follows_what_it_says() {
    let _theme = start();
    let app = an_app();
    let settings = gtk::Settings::default().expect("a display");
    let usual = settings.gtk_xft_dpi();
    let mut all_wrong = Vec::new();
    for height in HEIGHTS {
        let (prompt, _taken) = card_on(&app, (WIDTH, height));
        for approval in all_approvals() {
            prompt.show(&two(&approval));
            for change in ["new", "refused", "larger", "smaller"] {
                match change {
                    "refused" => {
                        prompt.not_decided(approval.id, "the daemon didn't take it, try once more");
                    }
                    "larger" => settings.set_gtk_xft_dpi(usual * 3 / 2),
                    "smaller" => settings.set_gtk_xft_dpi(usual),
                    _ => {}
                }
                wait(100);
                if gtk4_layer_shell::is_supported() {
                    // Drawn: the window has to find its size by itself.
                    wait(400);
                } else {
                    lay_out(prompt.window());
                }
                let id = approval.id.number;
                let found = wrong(&prompt, height);
                let what = |w: &String| format!("approval {id} on {height}, {change}: {w}");
                all_wrong.extend(found.iter().map(what));
            }
        }
        prompt.window().destroy();
    }
    assert!(all_wrong.is_empty(), "\n{}", all_wrong.join("\n"));
}

/// The moment in which the card takes no answer begins when it is laid out, and again when it is
/// laid out otherwise. Needs a display.
#[test]
#[ignore = "needs a display"]
fn the_card_is_in_view_from_when_it_is_laid_out() {
    let _theme = start();
    let app = an_app();
    let (prompt, _taken) = card_on(&app, (WIDTH, 1000));
    let [short, .., long, _] = &*all_approvals() else {
        panic!("too few approvals");
    };
    prompt.show(std::slice::from_ref(short));
    assert_eq!(prompt.since(), None, "not laid out yet");
    wait(400);
    let first = prompt.since().expect("laid out");
    lay_out(prompt.window());
    // Another one waits now: the same card.
    prompt.show(&[short.clone(), long.clone()]);
    let settled = prompt.since().expect("still laid out");
    assert!(settled >= first);
    // However many come and go behind it from now on, it stays as it is.
    lay_out(prompt.window());
    let settled = prompt.since().expect("laid out");
    for others in [0, 1, 0, 2] {
        let mut waiting = vec![short.clone()];
        waiting.extend(std::iter::repeat_n(long.clone(), others));
        prompt.show(&waiting);
        lay_out(prompt.window());
        assert_eq!(prompt.since(), Some(settled), "{others} more waiting");
    }
    // The next takes its place.
    prompt.show(std::slice::from_ref(long));
    assert_eq!(prompt.since(), None, "the next isn't laid out yet");
    lay_out(prompt.window());
    let next = prompt.since().expect("laid out");
    assert!(next > settled);
    // It gets higher.
    wait(50);
    prompt.not_decided(long.id, "the daemon didn't take it, try once more");
    lay_out(prompt.window());
    let moved = prompt.since().expect("laid out");
    assert!(moved > next, "it moved");
    // The conversation's card was over it.
    wait(50);
    prompt.uncovered();
    assert!(prompt.since().expect("laid out") > moved, "seen only now");
    prompt.show(&[]);
    assert_eq!(prompt.since(), None, "gone");
    prompt.uncovered();
    assert_eq!(prompt.since(), None, "nothing to see");
}

/// A screen goes and another comes: until the card is laid out there it takes no answer. Needs a
/// display.
#[test]
#[ignore = "needs a display"]
fn another_screen_begins_the_moment_again() {
    let _theme = start();
    let app = an_app();
    let (prompt, _taken) = card_on(&app, (WIDTH, 1000));
    prompt.show(&approvals()[..1]);
    wait(400);
    lay_out(prompt.window());
    let first = prompt.since().expect("laid out");
    wait(ARM.as_millis() as u64);
    // What GTK says of it: the screen isn't really another.
    let screens = gtk::prelude::WidgetExt::display(prompt.window()).monitors();
    screens.items_changed(0, 1, 1);
    assert_eq!(prompt.since(), None, "not laid out there yet");
    prompt.decide(true, "key");
    prompt.decide(false, "key");
    assert!(!prompt.is_answered(), "answered without being in view");
    wait(400);
    lay_out(prompt.window());
    assert!(prompt.window().is_mapped(), "it came up again");
    assert!(prompt.since().expect("laid out") > first);
    prompt.decide(true, "key");
    assert!(!prompt.is_answered(), "answered too soon");
    wait(ARM.as_millis() as u64);
    prompt.decide(true, "key");
    assert!(prompt.is_answered());
    prompt.window().destroy();
}

/// Something lies over the card: by pointer or key, a yes only takes that away, and the moment begins
/// again. Needs a display.
#[test]
#[ignore = "needs a display"]
fn a_yes_for_a_covered_approval_only_uncovers_it() {
    let _theme = start();
    let app = an_app();
    let (prompt, _taken) = card_on(&app, (WIDTH, 1000));
    prompt.show(&approvals()[..1]);
    wait(400);
    lay_out(prompt.window());
    wait(ARM.as_millis() as u64);
    let covered = Rc::new(std::cell::Cell::new(true));
    let over = covered.clone();
    prompt.connect_covered(move || over.replace(false).into());
    for via in ["pointer", "key"] {
        covered.set(true);
        let before = prompt.since().expect("laid out");
        prompt.decide(true, via);
        assert!(!prompt.is_answered(), "a yes by {via} for what nobody saw");
        assert!(!covered.get(), "still under it");
        assert!(prompt.since().expect("laid out") > before);
        prompt.decide(true, via);
        assert!(!prompt.is_answered(), "answered too soon");
        wait(ARM.as_millis() as u64);
    }
    // A no is safe whatever was seen.
    covered.set(true);
    prompt.decide(false, "pointer");
    assert!(prompt.is_answered());
    prompt.window().destroy();
}

/// The progress sheet goes by itself a while after the request is done: what it lay over can be seen only
/// from then on. Needs a display.
#[test]
#[ignore = "needs a display"]
fn the_moment_begins_again_when_the_progress_sheet_has_gone() {
    let _theme = start();
    let app = an_app();
    let (prompt, _taken) = card_on(&app, (WIDTH, 1000));
    let progress = Progress::new(&app);
    let uncovered = prompt.clone();
    let goes = move |_: &_, _: &_| uncovered.uncovered();
    progress.going().connect(Rc::new(goes));
    let chat = Chat::new("gallery".into(), "1".into());
    chat.started(nth(1), "Open Firefox", "bus");
    chat.finished(nth(1), true, "{}");
    let exchange = chat.exchange(nth(1)).expect("the request");
    progress.show(&exchange, &at_work_agents());
    prompt.show(&approvals()[..1]);
    wait(400);
    lay_out(prompt.window());
    let before = prompt.since().expect("laid out");
    assert!(progress.window().is_mapped());
    wait(3000);
    assert!(!progress.window().is_mapped(), "it goes by itself");
    assert!(prompt.since().expect("laid out") > before);
    prompt.decide(true, "key");
    assert!(!prompt.is_answered(), "answered too soon");
    progress.window().destroy();
    prompt.window().destroy();
}

/// Letters that some scripts join to one, without an end: no line breaks in there. The daemon writes
/// them out. A card that gets them all the same takes no yes. Needs a display.
#[test]
#[ignore = "needs a display"]
fn what_makes_it_wider_than_the_screen_is_not_approved() {
    let _theme = start();
    let app = an_app();
    let [first, second, ..] = &*approvals() else {
        panic!("too few approvals");
    };
    let with = |text: &str| {
        let command = Approval {
            detail: format!("$ rm -r ~/{text}\nrm -r ~/projects"),
            ..first.clone()
        };
        let button = Approval {
            target: format!("button \"{text}\" in firefox"),
            ..second.clone()
        };
        [("a command", command), ("a button", button)]
    };
    let written_out = "\u{1100}".repeat(12) + &"⟨U+1100⟩".repeat(288);
    for (what, approval) in with(&written_out) {
        for height in HEIGHTS {
            let (prompt, _taken) = card_on(&app, (WIDTH, height));
            prompt.show(&two(&approval));
            wait(400);
            let found = wrong(&prompt, height);
            assert!(found.is_empty(), "{what} on {height}: {found:?}");
            prompt.window().destroy();
        }
    }
    for (what, approval) in with(&"\u{1100}".repeat(300)) {
        // One card for both, and one that can be shown before and after.
        let (prompt, _taken) = card_on(&app, (WIDTH, 720));
        for (approval, fits) in [(first, true), (&approval, false), (first, true)] {
            prompt.show(std::slice::from_ref(approval));
            wait(400);
            lay_out(prompt.window());
            let window: &gtk::Widget = prompt.window().upcast_ref();
            let mapped = |class| find(window, class).expect("a card").is_mapped();
            assert_eq!(mapped("approval-card"), fits, "{what}");
            assert_eq!(mapped("too-wide"), !fits, "{what}");
            assert!(window.width() <= WIDTH, "{what}: {} wide", window.width());
            wait(ARM.as_millis() as u64);
            if !fits {
                prompt.decide(true, "key");
                assert!(!prompt.is_answered(), "{what}: approved");
                prompt.decide(false, "key");
                assert!(prompt.is_answered(), "{what}: a no is taken");
                // The daemon doesn't take it: the card says so, and it can be given again.
                prompt.not_decided(approval.id, "the daemon didn't take it, try once more");
                lay_out(prompt.window());
                let card = find(window, "too-wide").expect("the card");
                assert!(find(&card, "hint").expect("why").is_mapped(), "{what}");
                wait(ARM.as_millis() as u64);
                prompt.decide(false, "key");
                assert!(prompt.is_answered(), "{what}: a second no is taken");
            }
        }
        prompt.window().destroy();
    }
}

/// With large text the buttons are too wide for a narrow screen side by side: they go under each
/// other, and it can still be approved. Needs a display.
#[test]
#[ignore = "needs a display"]
fn on_a_narrow_screen_the_buttons_go_under_each_other() {
    let _theme = start();
    let app = an_app();
    let settings = gtk::Settings::default().expect("a display");
    settings.set_gtk_xft_dpi(96 * 1024 * 2);
    for (width, in_a_row) in [(480, false), (1000, true)] {
        let (prompt, _taken) = card_on(&app, (width, 1000));
        prompt.show(&approvals()[..1]);
        wait(400);
        lay_out(prompt.window());
        let window: &gtk::Widget = prompt.window().upcast_ref();
        let card = find(window, "approval-card").expect("the card");
        assert!(card.is_mapped(), "on {width} it says that it doesn't fit");
        assert!(window.width() <= width, "{} on {width}", window.width());
        let place = |class| {
            let button = find(&card, class).expect("a button");
            button.compute_bounds(window).expect("its place")
        };
        let (deny, approve) = (place("deny"), place("approve"));
        assert_eq!(deny.y() == approve.y(), in_a_row, "on {width}");
        assert!(in_a_row || deny.y() + deny.height() <= approve.y());
        prompt.window().destroy();
    }
}

/// A long path has no spaces to break a line at: the chat and the progress window break it anywhere.
/// Needs a display.
#[test]
#[ignore = "needs a display"]
fn a_long_path_widens_neither_the_chat_nor_the_progress_window() {
    let _theme = start();
    let app = an_app();
    let least = |path: &str| {
        let chat = Chat::new("gallery".into(), "1".into());
        chat.started(nth(1), path, "bus");
        chat.step(nth(1), &json!({ "said": format!("Opened {path}") }));
        chat.step(nth(1), &json!({ "answer": format!("It is in {path}") }));
        let view = ChatView::new(Box::new(|_, _, _, _| {}), None);
        view.show_chat(&chat);
        let progress = Progress::new(&app);
        let exchange = chat.exchange(nth(1)).expect("the request");
        progress.show(&exchange, &at_work_agents());
        let transcript = find(view.root().upcast_ref(), "transcript").expect("the transcript");
        let sheet = progress.window().child().expect("the sheet");
        let least = [transcript, sheet].map(|w| w.measure(Orientation::Horizontal, -1).0);
        progress.window().destroy();
        least
    };
    let long = format!("/home/anna/{}", "a".repeat(300));
    let [chat, progress] = least(&long);
    let [short_chat, short_progress] = least("/home/anna/a");
    // A single letter may be a little wider than another.
    assert!(chat <= short_chat + 20, "chat: {chat}, {short_chat}");
    assert!(
        progress <= short_progress + 20,
        "progress: {progress}, {short_progress}"
    );
}

/// Needs a display, as the gallery's pictures do. Takes a minute or two.
#[test]
#[ignore = "needs a display"]
fn a_command_that_is_cut_always_says_so() {
    let theme = start();
    let app = gtk::Application::new(None::<&str>, gio::ApplicationFlags::NON_UNIQUE);
    app.register(gio::Cancellable::NONE).expect("an app");
    let long = approvals().pop().expect("the long one");
    let mut id = 100;
    let (mut cuts, mut whole) = (0, 0);
    // Before GTK's own first frame, and after it: what that one loses, no later one brings. And on
    // a busy computer, where that frame comes late.
    let rounds = [
        (5, None),
        (400, None),
        (400, Some(0)),
        (400, Some(5)),
        (400, Some(20)),
    ];
    for (round, (pause, stall)) in rounds.into_iter().enumerate() {
        let pause = || {
            if let Some(at) = stall {
                glib::timeout_add_local_once(Duration::from_millis(at), || {
                    std::thread::sleep(Duration::from_millis(120));
                });
            }
            wait(pause);
        };
        for scheme in ["dark", "light"] {
            theme.scheme(scheme);
            // One card for them all, as on the desktop: a short command after a long one, too.
            let (prompt, _taken) = card_on(&app, (WIDTH, 560));
            for (lines, between) in [40, 1, 9, 10, 11, 200, 3, 18, 19, 20, 21]
                .into_iter()
                // A wrapped line is as long as the bar beside it lets it be.
                .flat_map(|lines| [(lines, "\n"), (lines, " && ")])
            {
                id += 1;
                let approval = Approval {
                    id: nth(id),
                    detail: vec!["$ rm -r ~/projects/old/build"; lines].join(between),
                    ..long.clone()
                };
                let what = format!("{lines} by {between:?}, {scheme}, round {round}");
                let mut count = |is_cut: bool| {
                    assert!(is_cut || lines < 40, "{what}: not cut");
                    assert!(!is_cut || lines > 3, "{what}: cut");
                    *(if is_cut { &mut cuts } else { &mut whole }) += 1;
                };
                prompt.show(std::slice::from_ref(&approval));
                pause();
                lay_out(prompt.window());
                count(cut(prompt.window().upcast_ref(), &format!("card, {what}")));
                // In the tall one all of the chat fits: no scrolling makes GTK lay it out again.
                for size in [(420, 900), (420, 520), (340, 300)] {
                    let (window, _view) = asking_chat(&approval, size);
                    pause();
                    let shown = window.child().expect("the chat");
                    lay_out(&shown);
                    count(cut(&shown, &format!("chat {size:?}, {what}")));
                    // Stop is below Deny and Approve: with it in view, so are they.
                    let stop = find(&shown, "stop").expect("Stop");
                    let transcript = find(&shown, "transcript").expect("the transcript");
                    let view = transcript.parent().expect("what it scrolls in");
                    let bounds = stop.compute_bounds(&view).expect("its place");
                    let bottom = bounds.y() + bounds.height();
                    assert!(
                        bounds.y() >= 0.0 && bottom <= view.height() as f32,
                        "chat {size:?}, {what}: Stop at {bottom} of {}",
                        view.height()
                    );
                    window.destroy();
                }
            }
            prompt.window().destroy();
        }
    }
    println!("{cuts} cut and {whole} whole, each said rightly");
}

#[test]
#[ignore = "opens a window, to look at"]
fn usage_gallery() {
    let theme = start();
    if let Some(folder) = std::env::var_os("GALLERY_PNG") {
        draw_all(&theme, Path::new(&folder));
        return;
    }
    theme.scheme("dark");
    let gallery = Gallery::new(520);
    let button = gtk::Button::with_label("Light");
    button.connect_clicked(move |button| {
        let light = button.label().as_deref() == Some("Light");
        theme.scheme(if light { "light" } else { "dark" });
        button.set_label(if light { "Dark" } else { "Light" });
    });
    gallery.page.prepend(&button);
    let main_loop = glib::MainLoop::new(None, false);
    let ends = main_loop.clone();
    gallery.window.connect_close_request(move |_| {
        ends.quit();
        glib::Propagation::Proceed
    });
    gallery.window.present();
    main_loop.run();
}
