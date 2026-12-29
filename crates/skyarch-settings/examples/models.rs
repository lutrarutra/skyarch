//! The pages "Agents", "API models" and "Local model" with made-up data: to look at, and as pictures.
//! They are the app's own; only what the daemon would say is made up.
//!
//! `GALLERY_PNG=folder cargo run -p skyarch-settings --example models` (`GALLERY_ONLY=program` for llama.cpp on the
//! page "Local model" alone, `clicks` for how a model clicks, `GALLERY_SCHEME=light` for one look) with any display, such as
//! `gtk4-broadwayd :5` and `GDK_BACKEND=broadway BROADWAY_DISPLAY=:5`.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib, graphene, gsk, pango};
use serde_json::json;
use skyarch_settings::agents::AgentsPage;
use skyarch_settings::api::ApiPage;
use skyarch_settings::local::LocalPage;
use skyarch_settings::usage;
use skyarch_system::agents::{
    About, AgentModel, AgentOption, Agents, Busy, Ended, InTerminal, Listed, Loaded, MadeUp, Needs,
    Offered, Positions, Pretended, Price, Program, Service, ServiceModel, Told, Unit, UnitBy,
    Wrong,
};
use skyarch_ui::{self as ui, Theme, picture};

const GB: u64 = 1_000_000_000;

fn model(id: &str, name: &str, efforts: &[&str]) -> AgentModel {
    AgentModel {
        id: id.into(),
        name: name.into(),
        efforts: efforts.iter().map(|&effort| effort.into()).collect(),
        ..AgentModel::default()
    }
}

fn agent(id: &str, name: &str, models: Vec<AgentModel>) -> AgentOption {
    AgentOption {
        id: id.into(),
        name: name.into(),
        installed: true,
        models,
        ..AgentOption::default()
    }
}

/// As the daemon would name it: by its service's name for it, or skyarch's.
fn title(model: &str) -> Option<String> {
    let known = [
        ("gemini-4-hydrogen", "Gemini 4 Hydrogen"),
        ("Qwen3-VL-4B-Instruct-Q8_0", "Qwen3-VL 4B"),
        ("Qwen3-VL-2B-Instruct-Q8_0", "Qwen3-VL 2B"),
    ];
    let known = known.iter().find(|(of, _)| *of == model);
    known.map(|(_, title)| (*title).to_owned())
}

/// One of the person's own in an agent's list.
fn shared(id: &str, efforts: &[&str]) -> AgentModel {
    let (server, exact) = id.split_once('/').expect("server/model");
    let named = title(exact).unwrap_or_else(|| exact.to_owned());
    AgentModel {
        shared: true,
        description: match server {
            "local" => "This computer",
            "openai" => "OpenAI",
            _ => "Gemini",
        }
        .into(),
        ..model(&format!("skyarch/{id}"), &named, efforts)
    }
}

fn service(id: &str, name: &str, works_with: &[&str], models: &[(&str, u64)]) -> Service {
    let models = models.iter().map(|&(model, size)| ServiceModel {
        name: format!("{id}/{model}"),
        model: model.into(),
        title: title(model),
        vision: (size > 0).then_some(true),
        size: (size > 0).then_some(size),
        ..ServiceModel::default()
    });
    Service {
        id: id.into(),
        name: name.into(),
        known: true,
        takes_key: id != "local",
        works_with: works_with.iter().map(|&agent| agent.into()).collect(),
        models: models.collect(),
        ..Service::default()
    }
}

/// A service's list that tells much of its models; all of it is made up.
fn told_much() -> Vec<Offered> {
    let one = |id: &str, title: &str, window, price: (u64, u64)| Offered {
        id: id.into(),
        title: Some(title.into()),
        about: About {
            window: Some(window),
            chats: Some(true),
            pictures: Some(true),
            tools: Some(true),
            price: Some(Price {
                input: price.0,
                output: price.1,
            }),
            ..About::default()
        },
    };
    let mut all = vec![
        one(
            "maker/large-3",
            "Maker: Large 3",
            1_000_000,
            (3_000_000, 15_000_000),
        ),
        one(
            "maker/writer-2",
            "Maker: Writer 2",
            131_072,
            (400_000, 1_200_000),
        ),
        one("other/swift", "Other: Swift", 262_144, (150_000, 600_000)),
        one("other/tiny", "Other: Tiny", 32_768, (0, 0)),
        one(
            "third/view-1",
            "Third: View 1",
            200_000,
            (1_000_000, 5_000_000),
        ),
        one("third/old", "Third: Old", 128_000, (500_000, 1_500_000)),
        one("maker/painter", "Maker: Painter", 8192, (0, 0)),
    ];
    all[1].about.pictures = Some(false);
    all[3].about.tools = Some(false);
    all[5].about.until = Some("2027-03-01".into());
    all[6].about.chats = Some(false);
    all
}

/// What the daemon would say: with everything in use, or on the first day.
fn pretended(used: bool) -> Pretended {
    let all = ["skyarch", "Codex", "Pi", "OpenCode"];
    let mut services = vec![
        service("local", "This computer", &all, &[]),
        service(
            "anthropic",
            "Anthropic",
            &["skyarch", "Claude Code", "Pi", "OpenCode"],
            &[],
        ),
        service("openai", "OpenAI", &all, &[]),
        service(
            "gemini",
            "Gemini",
            &["skyarch", "Pi", "OpenCode", "Antigravity"],
            &[],
        ),
        service("openrouter", "OpenRouter", &all, &[]),
    ];
    let own = agent("skyarch", "skyarch", Vec::new());
    if !used {
        return Pretended {
            listed: Some(Listed {
                agents: vec![own],
                default: "skyarch".into(),
            }),
            services,
            ..Pretended::default()
        };
    }
    let local = [
        ("Qwen3-VL-4B-Instruct-Q8_0", 47 * GB / 10),
        ("Qwen3-VL-2B-Instruct-Q8_0", 23 * GB / 10),
    ];
    services[0] = service("local", "This computer", &all, &local);
    services[2] = service(
        "openai",
        "OpenAI",
        &all,
        &[("gpt-6-luna", 0), ("gpt-6.2-sol", 0)],
    );
    services[2].has_key = true;
    let with = ["skyarch", "Pi", "OpenCode", "Antigravity"];
    services[3] = service("gemini", "Gemini", &with, &[("gemini-4-hydrogen", 0)]);
    services[3].has_key = true;

    let mut own = own;
    own.models = vec![
        model("local/Qwen3-VL-4B-Instruct-Q8_0", "Qwen3-VL 4B", &[]),
        model(
            "openai/gpt-6-luna",
            "gpt-6-luna",
            &["low", "medium", "high"],
        ),
    ];
    let levels = ["low", "medium", "high", "xhigh"];
    let mut claude = agent(
        "claude-code",
        "Claude Code",
        vec![
            AgentModel {
                default: true,
                ..model("default", "Default", &levels)
            },
            model("opus", "Claude Opus 5.6", &levels),
        ],
    );
    claude.signed_in = Some(true);
    claude.account = Some("Claude Pro".into());
    claude.default_model = Some("opus".into());
    let mut codex = agent(
        "codex",
        "Codex",
        vec![
            AgentModel {
                default: true,
                ..model("gpt-6.2-sol", "GPT-6.2 Sol", &levels)
            },
            shared("openai/gpt-6-luna", &levels),
            shared("local/Qwen3-VL-4B-Instruct-Q8_0", &[]),
        ],
    );
    codex.accounts = vec![("openai".into(), "OpenAI".into())];
    codex.version = Some("0.180.0".into());
    codex.signed_in = Some(true);
    codex.account = Some("ChatGPT Plus".into());
    codex.adds_models = true;
    codex.default_effort = Some("high".into());
    codex.unfit = vec![("Gemini 4 Hydrogen".into(), "Doesn't work with Codex".into())];
    let mut pi = agent("pi", "Pi", vec![shared("gemini/gemini-4-hydrogen", &[])]);
    pi.signed_in = Some(false);
    pi.default_model = Some("skyarch/gemini/gemini-4-hydrogen".into());
    let mut opencode = agent("opencode", "OpenCode", Vec::new());
    opencode.signed_in = Some(false);
    let mut antigravity = agent("antigravity", "Antigravity", Vec::new());
    antigravity.installed = false;
    for agent in [&mut claude, &mut codex, &mut pi, &mut opencode] {
        (agent.terminal.shared, agent.terminal.copy) = (true, true);
    }
    claude.version = Some("2.1.352".into());
    pi.version = Some("1.11.0".into());
    opencode.version = Some("2.6.6".into());
    claude.terminal = InTerminal {
        own: Some(Some("2.1.358".into())),
        develops: Some(true),
        ..claude.terminal
    };

    let now = usage::now();
    let limits = json!([{ "agent": "codex", "name": "Codex", "billing": "subscription",
        "read_at": now - 180, "tightest": "5h", "limits": [
            { "id": "5h", "label": "5 hours", "used_percent": 26, "state": "ok",
              "resets_at": now + 7800, "read_at": now - 180 },
            { "id": "7d", "label": "Weekly", "used_percent": 33, "state": "ok",
              "resets_at": now + 270_000, "read_at": now - 180 }] }]);
    Pretended {
        listed: Some(Listed {
            agents: vec![own, claude, codex, pi, opencode, antigravity],
            default: "skyarch".into(),
        }),
        services,
        active: "local/Qwen3-VL-4B-Instruct-Q8_0".into(),
        limits: limits.to_string(),
        offered: ["gpt-5.5", "gpt-6-luna", "gpt-6.2-sol", "gpt-6.2-sol-mini"]
            .map(|id| Offered {
                id: id.to_owned(),
                ..Offered::default()
            })
            .to_vec(),
        loaded: Some(Loaded {
            model: "local/Qwen3-VL-4B-Instruct-Q8_0".into(),
            memory: Some(51 * GB / 10),
            of: Some(16 * GB),
        }),
        program: Program {
            installed: true,
            removable: true,
            ..Program::default()
        },
        ..Pretended::default()
    }
}

/// Services of the person's own whose address isn't agreed to, and what else keeps one from being asked.
fn unsure() -> Pretended {
    let own = |id: &str, url: &str, needs, has_key| Service {
        known: false,
        url: url.into(),
        needs: Some(needs),
        has_key,
        ..service(id, id, &["skyarch", "Pi", "OpenCode"], &[("small", 0)])
    };
    Pretended {
        services: vec![
            own("office", "https://models.example.com", Needs::NewKey, false),
            own("lab", "http://192.168.1.20:8000", Needs::Confirm, true),
            own("nas", "http://nas:8000", Needs::Address, false),
        ],
        ..Pretended::default()
    }
}

/// Without a keyring.
fn without_keyring() -> Pretended {
    let mut pretended = pretended(false);
    for service in pretended.services.iter_mut().filter(|s| s.takes_key) {
        service.needs = Some(Needs::Keyring);
    }
    pretended
}

/// A page of the three, and what has to be kept for it.
fn page(name: &str, daemon: &MadeUp, toasts: &ui::Toasts) -> gtk::Widget {
    let agents: Arc<dyn Agents> = Arc::new(daemon.clone());
    fn kept<P: 'static>(page: &Rc<P>, root: &gtk::Widget) -> gtk::Widget {
        // With its widget.
        let page = std::cell::RefCell::new(Some(page.clone()));
        root.connect_destroy(move |_| drop(page.take()));
        root.clone()
    }
    match name {
        "api" => {
            let page = ApiPage::with(agents, toasts);
            kept(&page, page.root())
        }
        "local" => {
            let page = LocalPage::with(agents, toasts);
            kept(&page, page.root())
        }
        _ => {
            let page = AgentsPage::with(agents, toasts);
            let opened = page.clone();
            glib::timeout_add_local_once(Duration::from_millis(300), move || opened.open("codex"));
            kept(&page, page.root())
        }
    }
}

/// Lets what waits for another thread or a moment come.
fn wait() {
    picture::wait(900);
    picture::settle();
}

/// The settings window, with `front` of the three pages.
fn window(app: &gtk::Application, front: &str, daemon: &MadeUp) -> gtk::ApplicationWindow {
    let window = ui::window(app, "Settings", (900, 770));
    let sidebar = ui::Sidebar::new("Settings");
    let toasts = ui::Toasts::new(sidebar.root());
    for (group, name, title, icon) in [
        ("Connections", "network", "Network", "wifi"),
        ("", "bluetooth", "Bluetooth", "bluetooth"),
        ("Devices", "display", "Display", "monitor"),
        ("", "sound", "Sound", "volume-2"),
        ("", "keyboard", "Keyboard & pointer", "keyboard"),
        ("", "shortcuts", "Shortcuts", "zap"),
        ("", "power", "Power", "battery"),
        ("Desktop", "appearance", "Appearance", "palette"),
        ("", "defaults", "Default apps", "layout-grid"),
        ("Agent", "agents", "Agents", "bot"),
        ("", "api", "API models", "key-round"),
        ("", "local", "Local model", "hard-drive"),
        ("", "voice", "Voice", "mic"),
        ("System", "region", "Date, time & region", "calendar"),
        ("", "about", "About", "info"),
    ] {
        if !group.is_empty() {
            sidebar.group(group);
        }
        let place = ui::column();
        place.append(&ui::page_title(title));
        if name == front {
            place.append(&page(name, daemon, &toasts));
        }
        let scrolled = ui::scrolled(&place);
        scrolled.set_hscrollbar_policy(gtk::PolicyType::Never);
        // The whole page in the picture.
        scrolled.set_propagate_natural_height(true);
        scrolled.set_vscrollbar_policy(gtk::PolicyType::Never);
        sidebar.add(name, title, &format!("lucide-{icon}-symbolic"), &scrolled);
    }
    sidebar.stack().set_visible_child_name(front);
    window.set_child(Some(toasts.root()));
    // The window doesn't hold what switches its pages.
    std::mem::forget(sidebar);
    window
}

/// Draws what's in `window` to a picture of its own.
fn take(window: &gtk::Window, scheme: &str, folder: &Path, name: &str) -> gdk::Texture {
    window.present();
    wait();
    let content = window.child().expect("its content");
    picture::lay_out(&content);
    picture::draw(&content, scheme, folder, name);
    let file = folder.join(format!("{name}-{scheme}-1.png"));
    let drawn = gdk::Texture::from_filename(&file).expect("the picture");
    std::fs::remove_file(file).expect("a part, now in memory");
    drawn
}

/// A page alone, on the first day.
fn first(app: &gtk::Application, name: &str, title: &str, height: i32) -> gtk::Window {
    alone(app, name, title, (500, height), pretended(false))
}

/// A page alone, with what `pretended` says.
fn alone(
    app: &gtk::Application,
    name: &str,
    title: &str,
    size: (i32, i32),
    pretended: Pretended,
) -> gtk::Window {
    let window = ui::window(app, "Settings", size);
    let place = ui::column();
    let scrolled = ui::scrolled(&place);
    scrolled.set_propagate_natural_height(true);
    scrolled.set_vscrollbar_policy(gtk::PolicyType::Never);
    let toasts = ui::Toasts::new(&scrolled);
    place.append(&ui::page_title(title));
    place.append(&page(name, &MadeUp::new(pretended), &toasts));
    window.set_child(Some(toasts.root()));
    window.upcast()
}

/// The dialog that a press on the button called `spoken` opens.
fn pressed(app: &gtk::Application, front: &impl IsA<gtk::Widget>, spoken: &str) -> gtk::Window {
    opened(
        app,
        &button_with(front.upcast_ref(), spoken).expect("the button"),
    )
}

/// The dialog that `button` opens.
fn opened(app: &gtk::Application, button: &gtk::Button) -> gtk::Window {
    button.emit_clicked();
    let windows = app.windows();
    let all = gtk::Window::list_toplevels();
    all.into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
        .find(|window| window.transient_for().is_some() && !windows.contains(window))
        .expect("its dialog")
}

/// The first list to choose from in `widget`.
fn dropdown(widget: &gtk::Widget) -> Option<gtk::DropDown> {
    let mut child = widget.first_child();
    while let Some(inside) = child {
        if let Some(found) = inside.downcast_ref::<gtk::DropDown>() {
            return Some(found.clone());
        }
        if let Some(found) = dropdown(&inside) {
            return Some(found);
        }
        child = inside.next_sibling();
    }
    None
}

/// The first button in `widget` with these words.
fn button_with(widget: &gtk::Widget, text: &str) -> Option<gtk::Button> {
    buttons_with(widget, text).into_iter().next()
}

fn buttons_with(widget: &gtk::Widget, text: &str) -> Vec<gtk::Button> {
    if !widget.get_visible() {
        return Vec::new();
    }
    if let Some(button) = widget.downcast_ref::<gtk::Button>()
        && words(widget).contains(text)
    {
        return vec![button.clone()];
    }
    let mut found = Vec::new();
    let mut child = widget.first_child();
    while let Some(inside) = child {
        found.extend(buttons_with(&inside, text));
        child = inside.next_sibling();
    }
    found
}

/// What is written in a widget.
fn words(widget: &gtk::Widget) -> String {
    let mut all = match widget.downcast_ref::<gtk::Label>() {
        Some(label) => label.text().to_string(),
        None => String::new(),
    };
    let mut child = widget.first_child();
    while let Some(inside) = child {
        all.push_str(&words(&inside));
        child = inside.next_sibling();
    }
    all
}

/// All the states of a page on one picture: the window at the left, the others beside it.
fn board(
    (first, main): (&str, &gdk::Texture),
    others: &[(&str, gdk::Texture)],
    words: &gtk::Widget,
    dark: bool,
    file: &Path,
) {
    const EDGE: f32 = 28.0;
    const LINE: f32 = 30.0;
    let (ink, behind) = if dark {
        (gdk::RGBA::new(0.8, 0.8, 0.82, 1.0), 0.03)
    } else {
        (gdk::RGBA::new(0.25, 0.25, 0.28, 1.0), 0.88)
    };
    let beside = others.iter().map(|(_, one)| one.width()).max().unwrap_or(0) as f32;
    let left = main.width() as f32;
    let mut low = EDGE + LINE + main.height() as f32;
    let snapshot = gtk::Snapshot::new();
    let put = |words_: &str, one: &gdk::Texture, x: f32, y: f32| {
        let layout = words.create_pango_layout(Some(words_));
        let mut font = pango::FontDescription::new();
        font.set_weight(pango::Weight::Semibold);
        layout.set_font_description(Some(&font));
        snapshot.save();
        snapshot.translate(&graphene::Point::new(x, y));
        snapshot.append_layout(&layout, &ink);
        snapshot.restore();
        let place = graphene::Rect::new(x, y + LINE, one.width() as f32, one.height() as f32);
        snapshot.append_texture(one, &place);
        y + LINE + one.height() as f32
    };
    put(first, main, EDGE, EDGE);
    let mut y = EDGE;
    for (words, one) in others {
        y = put(words, one, EDGE * 2.0 + left, y) + EDGE;
        low = low.max(y - EDGE);
    }
    let all = graphene::Rect::new(0.0, 0.0, EDGE * 3.0 + left + beside, low + EDGE);
    let drawn = snapshot.to_node().expect("the board");
    let behind = gsk::ColorNode::new(&gdk::RGBA::new(behind, behind, behind, 1.0), &all);
    let both = gsk::ContainerNode::new(&[behind.upcast(), drawn]);
    let renderer = gsk::CairoRenderer::new();
    renderer.realize(None::<&gdk::Surface>).expect("a renderer");
    renderer
        .render_texture(&both, Some(&all))
        .save_to_png(file)
        .expect("the board");
    renderer.unrealize();
}

/// What keeps a service from being asked, and what the person does about it.
fn draw_unsure(app: &gtk::Application, scheme: &str, folder: &Path) {
    let page = |height, pretended| alone(app, "api", "API models", (640, height), pretended);
    let front = page(700, unsure());
    let main = take(&front, scheme, folder, "part");
    let mut others = Vec::new();
    for (words, button) in [
        ("Confirm", "Confirm"),
        ("Address", "Address"),
        ("Add key", "Add key"),
    ] {
        let dialog = pressed(app, &front, button);
        others.push((words, take(&dialog, scheme, folder, "part")));
        dialog.destroy();
    }
    let none = page(560, without_keyring());
    others.push(("Without a keyring", take(&none, scheme, folder, "part")));
    let file = folder.join(format!("skyarch-settings-address-{scheme}.png"));
    board(
        ("The page", &main),
        &others,
        front.upcast_ref(),
        scheme == "dark",
        &file,
    );
    for window in app.windows() {
        window.destroy();
    }
}

/// Adding a service: asking it, a wrong key, an address that nobody answers at, choosing, and one without a list.
fn draw_adding(app: &gtk::Application, scheme: &str, folder: &Path) {
    let with = |change: fn(&mut Pretended)| {
        let mut pretended = pretended(false);
        pretended.offered = told_much();
        change(&mut pretended);
        let page = alone(app, "api", "API models", (560, 640), pretended);
        page.present();
        wait();
        page
    };
    // Opens the dialog, fills it in and presses its button.
    let ask = |front: &gtk::Window, which: u32, typed: &[&str]| {
        let dialog = pressed(app, front, "Add a service");
        dropdown(dialog.upcast_ref())
            .expect("the services")
            .set_selected(which);
        let fields = entries(dialog.upcast_ref());
        for (field, text) in fields.iter().zip(typed) {
            field.set_text(text);
        }
        button_named(dialog.upcast_ref(), "Add")
            .expect("its button")
            .emit_clicked();
        dialog
    };
    let mut others = Vec::new();

    let waits = with(|p| p.takes = Duration::from_secs(20));
    let main = take(
        &ask(&waits, 3, &["", "", "made-up"]),
        scheme,
        folder,
        "part",
    );

    let wrong = with(|p| {
        let why = "OpenRouter doesn't accept this key.";
        p.wrong = Some((Wrong::Key, why.into()));
    });
    let dialog = ask(&wrong, 3, &["", "", "made-up"]);
    others.push(("A wrong key", take(&dialog, scheme, folder, "part")));

    let silent = with(|p| {
        let why = "Nothing answers at http://192.168.1.20:8000.";
        p.wrong = Some((Wrong::Address, why.into()));
    });
    let dialog = ask(&silent, 4, &["office", "http://192.168.1.20:8000"]);
    others.push(("No answer", take(&dialog, scheme, folder, "part")));

    let dialog_of = |front: &gtk::Window| {
        let all = gtk::Window::list_toplevels();
        all.into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
            .find(|window| window.transient_for().as_ref() == Some(front) && window.is_visible())
            .expect("its dialog")
    };
    let right = with(|_| {});
    ask(&right, 3, &["", "", "made-up"]);
    wait();
    let dialog = dialog_of(&right);
    others.push(("Choosing", take(&dialog, scheme, folder, "part")));
    button_named(dialog.upcast_ref(), "Done")
        .expect("its button")
        .emit_clicked();
    others.push(("Done with none on", take(&dialog, scheme, folder, "part")));

    let listless = with(|p| {
        let why = "office answers, but has no list of its models.";
        p.wrong = Some((Wrong::NoList, why.into()));
    });
    let dialog = ask(&listless, 4, &["office", "http://192.168.1.20:8000"]);
    others.push(("Without a list", take(&dialog, scheme, folder, "part")));
    button_named(dialog.upcast_ref(), "Add without a list")
        .expect("the other button")
        .emit_clicked();
    wait();
    let by_hand = take(&dialog_of(&listless), scheme, folder, "part");
    others.push(("By hand", by_hand));

    let file = folder.join(format!("skyarch-models-adding-{scheme}.png"));
    board(
        ("Asking", &main),
        &others,
        right.upcast_ref(),
        scheme == "dark",
        &file,
    );
    for window in gtk::Window::list_toplevels() {
        if let Ok(window) = window.downcast::<gtk::Window>() {
            window.destroy();
        }
    }
}

/// The page with models of which something is known, one that is gone, and a service nobody knows all of.
fn draw_known(app: &gtk::Application, scheme: &str, folder: &Path) {
    let mut pretended = pretended(true);
    let mut offered = told_much();
    offered.truncate(3);
    let mut openrouter = service("openrouter", "OpenRouter", &["skyarch", "Codex", "Pi"], &[]);
    openrouter.has_key = true;
    openrouter.models = offered
        .into_iter()
        .enumerate()
        .map(|(at, one)| ServiceModel {
            name: format!("openrouter/{}", one.id),
            model: one.id,
            title: one.title,
            vision: one.about.pictures,
            about: one.about,
            gone: at == 2,
            ..ServiceModel::default()
        })
        .collect();
    let mut office = service("office", "office", &["skyarch", "Codex", "Pi"], &[]);
    office.known = false;
    office.has_key = true;
    office.url = "http://192.168.1.20:8000".into();
    office.unsure = vec!["Codex".into()];
    pretended.services = vec![openrouter, office];
    let page = alone(app, "api", "API models", (640, 700), pretended);
    let main = take(&page, scheme, folder, "part");
    let file = folder.join(format!("skyarch-models-known-{scheme}.png"));
    board(
        ("The page", &main),
        &[],
        page.upcast_ref(),
        scheme == "dark",
        &file,
    );
    page.destroy();
}

/// llama.cpp on the page "Local model": offered, being installed, not offered for this computer, installed, and what
/// comes between.
fn draw_program(app: &gtk::Application, scheme: &str, folder: &Path) {
    let offered = || Program {
        offered: true,
        download: Some(31_400_000),
        ..Program::default()
    };
    let installed = || Program {
        installed: true,
        removable: true,
        ..Program::default()
    };
    // With models that are here, or none yet.
    let page = |program: Program, models: bool| {
        let mut pretended = pretended(models);
        pretended.loaded = None;
        pretended.program = program;
        let page = alone(app, "local", "Local model", (560, 640), pretended);
        page.present();
        wait();
        page
    };
    let front = page(offered(), false);
    let main = take(&front, scheme, folder, "part");
    let mut others = Vec::new();
    let mut add = |words, window: &gtk::Window| {
        others.push((words, take(window, scheme, folder, "part")));
    };
    button_named(front.upcast_ref(), "Download")
        .expect("a suggestion")
        .emit_clicked();
    wait();
    // Once in a program's life, so in the first look alone.
    let offer = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
        .find(|window| window.transient_for().as_ref() == Some(&front));
    if let Some(offer) = offer {
        add("A download offers it too", &offer);
    }
    let busy = Program {
        busy: Some(Busy {
            words: "Fetching packages: 40%".into(),
            percent: Some(40),
            about: "Downloads 31\u{a0}MB. Upgrades 12 packages of the system along with it.".into(),
            stops: true,
            ..Busy::default()
        }),
        ..offered()
    };
    add("Being installed", &page(busy, false));
    add("Not offered here", &page(Program::default(), false));
    let ended = Some(Ended {
        why: "llama.cpp isn't installed: the password wasn't given".into(),
        ..Ended::default()
    });
    let failed = Program { ended, ..offered() };
    add("It didn't work", &page(failed, false));
    let here = page(installed(), true);
    add("Installed", &here);
    add("Removing it", &pressed(app, &here, "Remove"));
    let file = folder.join(format!("skyarch-local-install-{scheme}.png"));
    board(
        ("Offered", &main),
        &others,
        front.upcast_ref(),
        scheme == "dark",
        &file,
    );
    for window in gtk::Window::list_toplevels() {
        if let Ok(window) = window.downcast::<gtk::Window>() {
            window.destroy();
        }
    }
}

/// How a model clicks: tested, not tested, chosen by the person, and checked.
fn draw_clicks(app: &gtk::Application, scheme: &str, folder: &Path) {
    let with = |change: fn(&mut Positions)| {
        let mut pretended = pretended(true);
        for service in &mut pretended.services {
            for model in &mut service.models {
                change(&mut model.positions);
            }
        }
        pretended
    };
    let page = |name, title, change| {
        let page = alone(app, name, title, (560, 640), with(change));
        page.present();
        wait();
        page
    };
    let tested = |known: &mut Positions| known.tested = Some("Q8_0".into());
    let front = page("local", "Local model", tested);
    let main = take(&front, scheme, folder, "part");
    let ask =
        |front: &gtk::Window| opened(app, &button_about(front.upcast_ref(), "How ").expect("one"));
    let mut others = vec![(
        "Tested, on this computer",
        take(&ask(&front), scheme, folder, "part"),
    )];
    let api = page("api", "API models", |_| {});
    let dialog = ask(&api);
    others.push((
        "Not tested, of a service",
        take(&dialog, scheme, folder, "part"),
    ));
    button_named(dialog.upcast_ref(), "Check now")
        .expect("its button")
        .emit_clicked();
    wait();
    others.push(("Checked", take(&dialog, scheme, folder, "part")));
    let chosen = page("api", "API models", |known| {
        known.tested = Some("API".into());
        known.automatic = Unit::Pixels;
        (known.used, known.by) = (Unit::Thousandths, UnitBy::Person);
    });
    others.push(("Chosen", take(&ask(&chosen), scheme, folder, "part")));
    others.push(("API models", take(&api, scheme, folder, "part")));
    let file = folder.join(format!("skyarch-models-clicks-{scheme}.png"));
    board(
        ("The page", &main),
        &others,
        front.upcast_ref(),
        scheme == "dark",
        &file,
    );
    for window in gtk::Window::list_toplevels() {
        if let Ok(window) = window.downcast::<gtk::Window>() {
            window.destroy();
        }
    }
}

/// The first button in `widget` whose tooltip begins so.
fn button_about(widget: &gtk::Widget, about: &str) -> Option<gtk::Button> {
    if let Some(button) = widget.downcast_ref::<gtk::Button>()
        && button
            .tooltip_text()
            .is_some_and(|text| text.starts_with(about))
    {
        return Some(button.clone());
    }
    let mut child = widget.first_child();
    while let Some(inside) = child {
        if let Some(found) = button_about(&inside, about) {
            return Some(found);
        }
        child = inside.next_sibling();
    }
    None
}

/// The fields to type into, in their order.
fn entries(widget: &gtk::Widget) -> Vec<gtk::Editable> {
    let mut all = Vec::new();
    let mut child = widget.first_child();
    while let Some(inside) = child {
        match inside.is::<gtk::Entry>() || inside.is::<gtk::PasswordEntry>() {
            true => all.extend(inside.downcast_ref::<gtk::Editable>().cloned()),
            false => all.extend(entries(&inside)),
        }
        child = inside.next_sibling();
    }
    all
}

/// The first button in `widget` with these words alone.
fn button_named(widget: &gtk::Widget, text: &str) -> Option<gtk::Button> {
    if let Some(button) = widget.downcast_ref::<gtk::Button>()
        && words(widget) == text
    {
        return Some(button.clone());
    }
    let mut child = widget.first_child();
    while let Some(inside) = child {
        if let Some(found) = button_named(&inside, text) {
            return Some(found);
        }
        child = inside.next_sibling();
    }
    None
}

fn draw_all(app: &gtk::Application, theme: &Theme, folder: &Path) {
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_overlay_scrolling(false);
    }
    let one = std::env::var("GALLERY_SCHEME").ok();
    for scheme in ["dark", "light"] {
        if one.as_ref().is_some_and(|one| one != scheme) {
            continue;
        }
        theme.scheme(scheme);
        let only = std::env::var("GALLERY_ONLY").ok();
        if only.as_ref().is_none_or(|only| only == "clicks") {
            draw_clicks(app, scheme, folder);
        }
        if only.as_ref().is_none_or(|only| only == "program") {
            draw_program(app, scheme, folder);
        }
        if only.is_some() {
            continue;
        }
        draw_adding(app, scheme, folder);
        draw_known(app, scheme, folder);
        draw_unsure(app, scheme, folder);
        for name in ["api", "local", "agents"] {
            let daemon = MadeUp::new(pretended(true));
            let front = window(app, name, &daemon);
            front.present();
            wait();
            if name == "local" {
                button_with(front.upcast_ref(), "Download")
                    .expect("a suggestion")
                    .emit_clicked();
                wait();
                daemon.tell(Told::Downloading {
                    job: 1,
                    file: "Qwen3-VL-8B-Instruct-Q8_0.gguf".into(),
                    done: 38 * GB / 10,
                    total: 95 * GB / 10,
                });
            }
            let main = take(front.upcast_ref(), scheme, folder, "part");
            let mut others = Vec::new();
            let mut add = |words, window: gtk::Window| {
                others.push((words, take(&window, scheme, folder, "part")));
                window.destroy();
            };
            match name {
                "api" => {
                    add("On the first day", first(app, "api", "API models", 500));
                    let nothing = first(app, "api", "API models", 500);
                    nothing.present();
                    wait();
                    let dialog = pressed(app, &nothing, "Add a service");
                    let which = dropdown(dialog.upcast_ref()).expect("the services");
                    // After Anthropic and OpenAI.
                    which.set_selected(2);
                    add("Add a service: Gemini", dialog);
                    nothing.destroy();
                    add("Models", pressed(app, &front, "Models"));
                }
                "local" => {
                    add("On the first day", first(app, "local", "Local model", 640));
                    add("Find a model", pressed(app, &front, "Find a model"));
                }
                _ => {
                    add("Install", pressed(app, &front, "Install"));
                    let removes = buttons_with(front.upcast_ref(), "Remove");
                    add(
                        "Remove, with one of your own beside it",
                        opened(app, &removes[0]),
                    );
                    add(
                        "Remove, where the terminal uses it",
                        opened(app, &removes[1]),
                    );
                }
            }
            let file = folder.join(format!("skyarch-settings-{name}-{scheme}.png"));
            board(
                ("The page", &main),
                &others,
                front.upcast_ref(),
                scheme == "dark",
                &file,
            );
            for window in app.windows() {
                window.destroy();
            }
        }
    }
}

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("ai.skyarch.ModelsGallery")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(|app| {
        let theme = Theme::install(skyarch_settings::STYLE);
        skyarch_settings::logo::follow_scheme();
        picture::set_text_size();
        if let Some(folder) = std::env::var_os("GALLERY_PNG").map(PathBuf::from) {
            draw_all(app, &theme, &folder);
            app.quit();
            return;
        }
        theme.scheme("dark");
        window(app, "agents", &MadeUp::new(pretended(true))).present();
    });
    app.run()
}
