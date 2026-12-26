//! Shell toolkit spike: Paper's top bar (docs/reports/shell-toolkit.md) in GTK 4, as a
//! layer-shell surface through gtk4-layer-shell. The same bar is in ../quickshell/shell.qml.
//!
//! Left: the wordmark and workspaces 1–5 (the focused one underlined, live from Hyprland's event
//! socket through skyarch-hypr; click to switch). Middle: the agent's status pill; clicking it
//! cycles idle → acting → waiting for you, to compare the states. Right: the stop hint, the
//! microphone and the clock. `--dark` uses Paper's dark colours.

use std::thread;

use gtk::prelude::*;
use gtk::{Align, Application, ApplicationWindow, Button, CenterBox, CssProvider, Label, Orientation};
use gtk::{gdk, glib};
use gtk4_layer_shell::{Edge, Layer, LayerShell};
use skyarch_hypr::{Event, EventStream, Instance};

const HEIGHT: i32 = 38;
const WORKSPACES: i64 = 5;

/// Paper's colours: ground, line, ink, muted, the "needs you" accent (fill, line, dot, text), and
/// the "agent acting" blue.
struct Palette {
    ground: &'static str,
    line: &'static str,
    ink: &'static str,
    muted: &'static str,
    chip: &'static str,
    needs_fill: &'static str,
    needs_line: &'static str,
    needs_dot: &'static str,
    needs_text: &'static str,
    acting: &'static str,
}

const LIGHT: Palette = Palette {
    ground: "#FBF9F4",
    line: "#DDD6CA",
    ink: "#1D1B18",
    muted: "#5E5850",
    chip: "#F4F1EA",
    needs_fill: "#FFF1E8",
    needs_line: "#F1C3A6",
    needs_dot: "#C2410C",
    needs_text: "#9A3412",
    acting: "#1E4E8C",
};

const DARK: Palette = Palette {
    ground: "#1E1C19",
    line: "#36322C",
    ink: "#ECE6DA",
    muted: "#A89F91",
    chip: "#26231F",
    needs_fill: "#3A2419",
    needs_line: "#6B3A22",
    needs_dot: "#E8703F",
    needs_text: "#F59A6B",
    acting: "#8DB2E8",
};

fn css(p: &Palette) -> String {
    format!(
        "window.bar {{ background: {ground}; color: {ink}; font-family: Nunito, sans-serif; }}
         .rule {{ border-bottom: 1px solid {line}; }}
         .wordmark {{ font-size: 19px; font-weight: 600; }}
         button.workspace {{ min-width: 28px; min-height: 0; padding: 4px 0 2px; margin: 0;
             font-size: 13px; color: {muted}; background: none; border: none; border-radius: 0;
             box-shadow: none; border-bottom: 2px solid transparent; }}
         button.workspace.active {{ color: {ink}; font-weight: 600; border-bottom-color: {ink}; }}
         button.workspace:hover {{ color: {ink}; }}
         button.pill {{ min-height: 0; padding: 4px 14px 4px 10px; border-radius: 999px;
             background: {chip}; border: 1px solid {line}; box-shadow: none; font-size: 13px;
             color: {ink}; }}
         button.pill .dot {{ min-width: 9px; min-height: 9px; border-radius: 999px; background: {muted}; }}
         button.pill.acting .dot {{ background: {acting}; }}
         button.pill.needs {{ background: {needs_fill}; border-color: {needs_line}; }}
         button.pill.needs .dot {{ background: {needs_dot}; }}
         button.pill .state {{ font-weight: 600; }}
         button.pill.needs .state {{ color: {needs_text}; }}
         .muted {{ color: {muted}; font-size: 13px; }}
         .mono {{ font-family: Iosevka, monospace; font-size: 12px; }}
         .clock {{ font-size: 13px; font-weight: 500; }}",
        ground = p.ground,
        line = p.line,
        ink = p.ink,
        muted = p.muted,
        chip = p.chip,
        needs_fill = p.needs_fill,
        needs_line = p.needs_line,
        needs_dot = p.needs_dot,
        needs_text = p.needs_text,
        acting = p.acting,
    )
}

fn label(text: &str, classes: &[&str]) -> Label {
    let label = Label::new(Some(text));
    for class in classes {
        label.add_css_class(class);
    }
    label
}

fn main() -> glib::ExitCode {
    let dark = std::env::args().any(|a| a == "--dark");
    let app = Application::builder()
        .application_id("ai.skyarch.BarSpike")
        .build();
    app.connect_startup(move |_| {
        let provider = CssProvider::new();
        provider.load_from_string(&css(if dark { &DARK } else { &LIGHT }));
        gtk::style_context_add_provider_for_display(
            &gdk::Display::default().expect("a display"),
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    });
    app.connect_activate(build);
    // GTK would read our flags as its own.
    app.run_with_args::<&str>(&[])
}

fn build(app: &Application) {
    let window = ApplicationWindow::new(app);
    window.add_css_class("bar");
    window.set_title(Some("skyarch bar"));
    window.init_layer_shell();
    window.set_layer(Layer::Top);
    window.set_namespace(Some("skyarch-bar"));
    for edge in [Edge::Top, Edge::Left, Edge::Right] {
        window.set_anchor(edge, true);
    }
    window.auto_exclusive_zone_enable();
    window.set_default_size(-1, HEIGHT);

    let bar = CenterBox::new();
    bar.add_css_class("rule");
    bar.set_height_request(HEIGHT);
    bar.set_margin_start(14);
    bar.set_margin_end(14);

    // Left: wordmark and workspaces.
    let left = gtk::Box::new(Orientation::Horizontal, 24);
    left.append(&label("skyarch", &["wordmark"]));
    let spaces = gtk::Box::new(Orientation::Horizontal, 4);
    let hyprland = Instance::find().ok();
    let mut buttons = Vec::new();
    for n in 1..=WORKSPACES {
        let button = Button::with_label(&n.to_string());
        button.add_css_class("workspace");
        button.set_valign(Align::Center);
        // A button is labelled by its label child, which beats a label property: drop the link.
        button.reset_relation(gtk::AccessibleRelation::LabelledBy);
        button.update_property(&[gtk::accessible::Property::Label(&format!("Workspace {n}"))]);
        let hyprland = hyprland.clone();
        button.connect_clicked(move |_| {
            if let Some(h) = &hyprland {
                let _ = h.dispatch(&format!("hl.dsp.focus({{ workspace = {n} }})"));
            }
        });
        spaces.append(&button);
        buttons.push(button);
    }
    left.append(&spaces);
    bar.set_start_widget(Some(&left));

    // Middle: the agent's status.
    let pill = Button::new();
    pill.add_css_class("pill");
    pill.set_valign(Align::Center);
    let inside = gtk::Box::new(Orientation::Horizontal, 10);
    let dot = gtk::Box::new(Orientation::Horizontal, 0);
    dot.add_css_class("dot");
    dot.set_valign(Align::Center);
    let state = label("Idle", &["state"]);
    let detail = label("· say “hey sky” or press Super Space", &["muted"]);
    inside.append(&dot);
    inside.append(&state);
    inside.append(&detail);
    pill.set_child(Some(&inside));
    let states = [
        ("", "Idle", "· say “hey sky” or press Super Space"),
        ("acting", "Acting", "· reading the page in Firefox"),
        ("needs", "Waiting for you", "· skyarch wants to send a message"),
    ];
    let current = std::cell::Cell::new(0);
    pill.connect_clicked(move |pill| {
        let next = (current.get() + 1) % states.len();
        current.set(next);
        pill.remove_css_class("acting");
        pill.remove_css_class("needs");
        let (class, words, more) = states[next];
        if !class.is_empty() {
            pill.add_css_class(class);
        }
        state.set_label(words);
        detail.set_label(more);
    });
    bar.set_center_widget(Some(&pill));

    // Right: stop hint, microphone, clock.
    let right = gtk::Box::new(Orientation::Horizontal, 18);
    right.append(&label("stop agent · Super Shift Esc", &["muted", "mono"]));
    let mic = gtk::Image::from_icon_name("audio-input-microphone-symbolic");
    let mic_box = gtk::Box::new(Orientation::Horizontal, 6);
    mic_box.append(&mic);
    mic_box.append(&label("on", &["muted"]));
    right.append(&mic_box);
    let clock = label("", &["clock"]);
    let tick = {
        let clock = clock.clone();
        move || {
            if let Ok(now) = glib::DateTime::now_local()
                && let Ok(text) = now.format("%a %-d %b · %H:%M")
            {
                clock.set_label(&text);
            }
        }
    };
    tick();
    glib::timeout_add_seconds_local(1, move || {
        tick();
        glib::ControlFlow::Continue
    });
    right.append(&clock);
    bar.set_end_widget(Some(&right));

    window.set_child(Some(&bar));

    // Workspaces: the focused one now, then each change from the event socket.
    let show = move |focused: i64| {
        for (i, button) in buttons.iter().enumerate() {
            if i as i64 + 1 == focused {
                button.add_css_class("active");
            } else {
                button.remove_css_class("active");
            }
        }
    };
    if let Some(h) = &hyprland
        && let Ok(ws) = h.active_workspace()
    {
        show(ws.id);
    }
    if let Some(h) = hyprland {
        let (tx, rx) = async_channel::unbounded();
        thread::spawn(move || {
            let Ok(events) = EventStream::connect(&h) else {
                return;
            };
            for event in events.flatten() {
                if let Event::WorkspaceFocused { id, .. } = event
                    && tx.send_blocking(id).is_err()
                {
                    return;
                }
            }
        });
        glib::spawn_future_local(async move {
            while let Ok(id) = rx.recv().await {
                show(id);
            }
        });
    }

    window.present();
}
