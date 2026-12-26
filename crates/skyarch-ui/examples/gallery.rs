//! Every component of skyarch-ui on one page, to look at and to try with the keyboard:
//!
//! `cargo run -p skyarch-ui --example gallery`
//!
//! The first row switches between dark and light, and between the accents.
//!
//! With `GALLERY_PNG=folder` it draws everything there as pictures instead, dark and light, wide
//! and narrow, and ends. That needs no desktop: any display will do, such as `gtk4-broadwayd :5`
//! with `GDK_BACKEND=broadway BROADWAY_DISPLAY=:5`.
//!
//! `GALLERY_TEXT=150` has the text as large as with 150 % in the settings, in the window and in the
//! pictures; the shell's galleries take it too.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Orientation, glib};
use skyarch_ui::picture::{draw, lay_out, set_text_size, settle};
use skyarch_ui::{self as ui, Accent, Field, Row, Select, Size, Theme, Tone, Variant};

/// The gallery's window, and what its pages need kept.
struct Gallery {
    window: gtk::ApplicationWindow,
    /// Each page, by its name.
    pages: Vec<(&'static str, gtk::Box)>,
    sidebar: Rc<ui::Sidebar>,
    _tabs: Vec<Rc<ui::Tabs>>,
}

fn section(page: &gtk::Box, title: &str) -> gtk::Box {
    page.append(&ui::heading(title));
    let card = ui::card();
    page.append(&card);
    card
}

/// Controls beside each other, on as many lines as they need.
fn line(card: &gtk::Box, widgets: &[&gtk::Widget]) {
    let line = gtk::FlowBox::new();
    line.set_selection_mode(gtk::SelectionMode::None);
    line.set_max_children_per_line(12);
    line.set_column_spacing(8);
    line.set_row_spacing(8);
    for widget in widgets {
        widget.set_halign(gtk::Align::Start);
        line.append(*widget);
    }
    card.append(&line);
}

fn buttons() -> gtk::Box {
    let page = ui::column();
    page.append(&ui::page_title("Buttons"));
    for (title, size) in [
        ("Medium", Size::Medium),
        ("Small", Size::Small),
        ("Large", Size::Large),
    ] {
        let card = section(&page, title);
        let made = Variant::ALL.map(|variant| {
            let button = ui::button(&format!("{variant:?}"), variant);
            ui::dress(&button, variant, size);
            button
        });
        line(&card, &made.each_ref().map(|button| button.upcast_ref()));
    }
    let card = section(&page, "With an icon, busy, and off");
    let download = ui::button_with_icon("lucide-download-symbolic", "Download", Variant::Outline);
    let busy = ui::button_with_icon("lucide-refresh-cw-symbolic", "Connecting", Variant::Solid);
    ui::set_busy(&busy, true);
    let off = ui::button("Can't be pressed", Variant::Solid);
    off.set_sensitive(false);
    let alone = ui::icon_button("lucide-settings-symbolic", "Settings");
    let remove = ui::confirm_button(
        "lucide-trash-2-symbolic",
        "Forget",
        "Forget the network",
        || println!("forgotten"),
    );
    line(
        &card,
        &[
            download.upcast_ref(),
            busy.upcast_ref(),
            off.upcast_ref(),
            alone.upcast_ref(),
            remove.upcast_ref(),
        ],
    );
    let card = section(&page, "Badges and keys");
    let badges = Tone::ALL.map(|tone| ui::badge(&format!("{tone:?}"), tone));
    line(&card, &badges.each_ref().map(|badge| badge.upcast_ref()));
    line(
        &card,
        &[ui::key("Super").upcast_ref(), ui::key("Space").upcast_ref()],
    );
    page
}

fn choices(spoken: &str, search: bool) -> Select {
    let select = if search {
        Select::searchable(spoken)
    } else {
        Select::new(spoken)
    };
    let layouts = [
        ("us", "English (US)"),
        ("gb", "English (UK)"),
        ("de", "German"),
        ("ch", "German (Switzerland)"),
        ("fi", "Finnish"),
        ("fr", "French"),
    ];
    select.set_choices(&layouts);
    select.choose(Some("fi"));
    select
}

fn fields() -> gtk::Box {
    let page = ui::column();
    page.append(&ui::page_title("Fields"));
    let card = section(&page, "Input, label, help, error");
    let name = Field::new("Name", &ui::input("skyarch"))
        .with_help("How this computer shows to others on the network.");
    card.append(name.root());
    let wrong = ui::input("");
    wrong.set_text("my computer");
    let wrong = Field::new("Name", &wrong).with_help("Not shown while there is an error.");
    wrong.set_error(Some("A name has letters, digits and hyphens, no spaces."));
    card.append(wrong.root());
    card.append(Field::new("Password", &ui::password("Password")).root());
    let off = ui::input("Can't be changed");
    off.set_sensitive(false);
    card.append(&off);
    card.append(&ui::search("Search networks"));
    card.append(&ui::spin("Scale in per cent", (50.0, 300.0), 25.0));
    let card = section(&page, "Select, and combobox with a search");
    card.append(Field::new("Keyboard layout", choices("Layout", false).root()).root());
    card.append(Field::new("Keyboard layout", choices("Layout", true).root()).root());
    let card = section(&page, "Checkbox, switch, slider");
    let on = ui::checkbox("Connect by itself");
    on.set_active(true);
    card.append(&on);
    card.append(&ui::checkbox("Share with other accounts"));
    let list = ui::list();
    for (name, detail, state) in [("Bluetooth", "On", true), ("Night light", "Off", false)] {
        let switch = ui::switch();
        switch.set_active(state);
        list.append(Row::new(name, detail).with(&switch).root());
    }
    let off = ui::switch();
    off.set_sensitive(false);
    list.append(
        Row::new("Aeroplane mode", "This computer has no radio")
            .with(&off)
            .root(),
    );
    card.append(&list);
    let volume = ui::slider("Volume", (0.0, 100.0), 5.0);
    volume.set_value(60.0);
    card.append(&volume);
    let marked = ui::slider("Pointer speed", (0.0, 2.0), 1.0);
    marked.add_css_class("marked");
    for (at, name) in ["Slow", "Normal", "Fast"].into_iter().enumerate() {
        marked.add_mark(at as f64, gtk::PositionType::Bottom, Some(name));
    }
    marked.set_value(1.0);
    card.append(&marked);
    let card = section(&page, "Radio cards");
    let cards = ui::RadioCards::new("Power profile", Orientation::Vertical);
    cards.add(
        "saver",
        "Power saver",
        "Slower, quieter, and longer on the battery.",
        "lucide-leaf-symbolic",
    );
    cards.add("balanced", "Balanced", "For most days.", "");
    cards
        .add(
            "fast",
            "Performance",
            "Not on this computer.",
            "lucide-zap-symbolic",
        )
        .set_sensitive(false);
    cards.choose(Some("saver"));
    card.append(cards.root());
    let accents = ui::RadioCards::new("Accent colour", Orientation::Horizontal);
    accents.root().set_halign(gtk::Align::Start);
    for accent in ui::Accent::ALL {
        accents.add_accent(accent);
    }
    accents.choose(Some("teal"));
    card.append(accents.root());
    card.append(&ui::calendar("Date"));
    page
}

fn lists() -> gtk::Box {
    let page = ui::column();
    page.append(&ui::page_title("Lists and cards"));
    page.append(&ui::muted(
        "A row has a name, a quieter line, and what there is to do.",
    ));
    page.append(&ui::heading("Networks"));
    let list = ui::list();
    list.append(
        Row::new("Attic", "Connected")
            .with_icon("lucide-wifi-symbolic")
            .with(&ui::badge("In use", Tone::Good))
            .with(&ui::button("Disconnect", Variant::Outline))
            .root(),
    );
    list.append(
        Row::new("Neighbour", "Secured")
            .with_icon("lucide-wifi-low-symbolic")
            .with(&ui::button("Connect", Variant::Outline))
            .root(),
    );
    list.append(
        &Row::new("Another network…", "One that hides its name")
            .into_button(|_| println!("another")),
    );
    page.append(&list);
    page.append(&ui::heading("Something folded"));
    let folded = ui::card();
    folded.append(&ui::code("192.168.1.20/24"));
    let content = gtk::Box::new(Orientation::Horizontal, 10);
    content.append(&ui::texts("Details", "Addresses and DNS"));
    let chevron = ui::icon("lucide-chevron-down-symbolic");
    chevron.add_css_class("chevron");
    content.append(&chevron);
    let open = gtk::Button::new();
    open.set_child(Some(&content));
    open.add_css_class("ui-row");
    let folds = ui::list();
    let sliding = ui::opener(&open, &folded);
    folds.append(&open);
    folds.append(&sliding);
    page.append(&folds);
    page.append(&ui::heading("Signing in"));
    for asking in [false, true] {
        let card = ui::SignInCard::new(
            "agent-codex",
            "Sign in to Codex",
            "Getting your account and its models…",
        );
        card.set_why("You sign in with Codex itself: skyarch never sees the credentials.");
        card.show_asking(asking);
        page.append(card.root());
    }
    page
}

fn states(tabs: &mut Vec<Rc<ui::Tabs>>) -> gtk::Box {
    let page = ui::column();
    page.append(&ui::page_title("States"));
    let card = section(&page, "Tabs");
    for quiet in [false, true] {
        let stack = ui::pages();
        let bar = if quiet {
            ui::Tabs::quiet(&stack, "Quiet tabs")
        } else {
            ui::Tabs::new(&stack, "Tabs")
        };
        for (name, title, icon) in [
            ("skyarch", "skyarch", "skyarch"),
            ("codex", "Codex", "agent-codex"),
        ] {
            bar.add(
                name,
                title,
                Some(icon),
                &ui::muted(&format!("{title}'s page")),
            );
        }
        card.append(bar.root());
        card.append(&stack);
        tabs.push(bar);
    }
    page.append(&ui::heading("Notices"));
    for (tone, text) in [
        (Tone::Plain, "Changes apply at once."),
        (Tone::Accent, "A new version is ready to install."),
        (
            Tone::Good,
            "You're signed in, and everything is up to date.",
        ),
        (
            Tone::Warning,
            "What the agent sees is sent to another computer with this model.",
        ),
        (Tone::Bad, "NetworkManager isn't running."),
    ] {
        page.append(&ui::notice(text, tone));
    }
    page.append(&ui::heading("Keys held"));
    let rings = gtk::Box::new(Orientation::Horizontal, 16);
    for (tone, full) in [(Tone::Plain, 0.0), (Tone::Plain, 0.35), (Tone::Bad, 0.7)] {
        let ring = ui::Ring::new("lucide-hard-drive-symbolic", tone);
        ring.show(full);
        rings.append(ring.root());
    }
    page.append(&rings);
    page.append(&ui::heading("To download, and then to use"));
    let models = ui::list();
    for (name, detail, got, in_use) in [
        ("Small", "190 MB, 99 languages", ui::Got::Yes, true),
        ("Turbo", "574 MB, 99 languages", ui::Got::Yes, false),
        (
            "Medium",
            "539 MB, 99 languages",
            ui::Got::Part {
                done: 210_000_000,
                total: 539_000_000,
            },
            false,
        ),
        ("Tiny", "78 MB, English", ui::Got::No, false),
    ] {
        let row = ui::DownloadRow::new(name, detail);
        row.show(got, in_use);
        if name == "Tiny" {
            row.set_error(Some("The download ended early: no internet."));
        }
        models.append(row.root());
    }
    page.append(&models);
    let card = section(&page, "Progress and what is still loading");
    let level = ui::meter("Microphone level");
    level.set_value(0.6);
    card.append(&level);
    let bar = ui::progress("Downloading");
    bar.set_fraction(0.4);
    card.append(&bar);
    let done = ui::progress("Downloaded");
    done.add_css_class("done");
    done.set_fraction(1.0);
    card.append(&done);
    card.append(&ui::spinner());
    let loading = gtk::Box::new(Orientation::Horizontal, 12);
    loading.append(&ui::skeleton(32, 32));
    let lines = gtk::Box::new(Orientation::Vertical, 8);
    lines.set_hexpand(true);
    lines.append(&ui::skeleton(160, 12));
    lines.append(&ui::skeleton(-1, 12));
    loading.append(&lines);
    card.append(&loading);
    card.append(&ui::separator(Orientation::Horizontal));
    let card = section(&page, "Steps, one after the other");
    let steps = ui::Steps::new();
    let names = [
        ("Language", true),
        ("Network", true),
        ("Disk", false),
        ("You", false),
    ];
    steps.show(&names, 2);
    card.append(steps.root());
    let card = section(&page, "Nothing here");
    card.append(&ui::nothing(
        "lucide-bluetooth-symbolic",
        "This computer has no Bluetooth adapter.",
    ));
    page
}

/// Dialogs and toasts, which come over the window.
fn over(window: &gtk::ApplicationWindow, toasts: &ui::Toasts) -> gtk::Box {
    let page = ui::column();
    page.append(&ui::page_title("Over the window"));
    let card = section(&page, "Dialogs and toasts");
    let ask = ui::button("Password…", Variant::Outline);
    let parent = window.clone();
    ask.connect_clicked(move |_| password_dialog(&parent).present());
    let forget = ui::button("Forget…", Variant::Outline);
    let parent = window.clone();
    forget.connect_clicked(move |_| {
        forget_dialog(&parent);
    });
    let mut all: Vec<gtk::Widget> = vec![ask.upcast(), forget.upcast()];
    for tone in Tone::ALL {
        let button = ui::button(&format!("{tone:?} toast"), Variant::Ghost);
        let toasts = toasts.clone();
        button.connect_clicked(move |_| toasts.show("Connected to Attic.", tone));
        all.push(button.upcast());
    }
    line(&card, &all.iter().collect::<Vec<_>>());
    page
}

fn password_dialog(parent: &gtk::ApplicationWindow) -> ui::Dialog {
    let dialog = ui::Dialog::new(
        parent,
        "Connect to Attic",
        "The network asks for its password. NetworkManager keeps it.",
    );
    let field = Field::new("Password", &ui::password("Password of Attic"));
    dialog.body().append(field.root());
    dialog.add_cancel("Cancel");
    dialog.add_action("Connect", Variant::Solid);
    dialog
}

fn forget_dialog(parent: &gtk::ApplicationWindow) -> ui::Dialog {
    ui::confirm(
        parent,
        "Forget Attic?",
        "Its password is deleted, and this computer won't join it by itself.",
        "Forget",
        || println!("forgotten"),
    )
}

/// The first page's row that changes the look.
fn looks(theme: &Theme) -> gtk::Box {
    let list = ui::list();
    let light = ui::switch();
    let shown = theme.clone();
    light.connect_active_notify(move |light| {
        shown.scheme(if light.is_active() { "light" } else { "dark" });
    });
    list.append(Row::new("Light", "").with(&light).root());
    let accents = Select::new("Accent");
    accents.set_choices(&Accent::ALL.map(|accent| (accent.id, accent.name)));
    accents.choose(Some("blue"));
    let shown = theme.clone();
    accents.connect_chosen(move |id| shown.set_accent(Accent::by_id(id)));
    list.append(Row::new("Accent", "").with(accents.root()).root());
    list
}

impl Gallery {
    fn new(app: &gtk::Application, theme: &Theme, size: (i32, i32)) -> Gallery {
        let window = ui::window(app, "skyarch-ui", size);
        let sidebar = ui::Sidebar::new("Components");
        let toasts = ui::Toasts::new(sidebar.root());
        window.set_child(Some(toasts.root()));
        let mut tabs = Vec::new();
        let buttons = buttons();
        buttons.insert_child_after(&looks(theme), buttons.first_child().as_ref());
        let pages = vec![
            ("buttons", buttons),
            ("fields", fields()),
            ("lists", lists()),
            ("states", states(&mut tabs)),
            ("over", over(&window, &toasts)),
        ];
        sidebar.group("Components");
        for ((name, page), (title, icon)) in pages.iter().zip([
            ("Buttons", "lucide-circle-small-symbolic"),
            ("Fields", "lucide-sliders-horizontal-symbolic"),
            ("Lists", "lucide-layout-grid-symbolic"),
            ("States", "lucide-gauge-symbolic"),
            ("Over the window", "lucide-info-symbolic"),
        ]) {
            sidebar.add(name, title, icon, &ui::scrolled(page));
        }
        Gallery {
            window,
            pages,
            sidebar,
            _tabs: tabs,
        }
    }
}

fn draw_all(app: &gtk::Application, theme: &Theme, folder: &Path) {
    // Bars over the content fade away while nothing moves, and wouldn't be in the pictures.
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_overlay_scrolling(false);
    }
    for scheme in ["dark", "light"] {
        theme.scheme(scheme);
        for (shape, size) in [("", (860, 720)), ("-narrow", (320, 720))] {
            // A window for each page: nobody looks at the display, so it draws no frames to change
            // pages with.
            for at in 0..5 {
                let gallery = Gallery::new(app, theme, size);
                let (name, page) = &gallery.pages[at];
                gallery.sidebar.stack().set_visible_child_name(name);
                gallery.window.present();
                settle();
                lay_out(page);
                draw(page, scheme, folder, &format!("{name}{shape}"));
                if at == 0 {
                    let window = gallery.window.child().expect("the window's content");
                    lay_out(&window);
                    draw(&window, scheme, folder, &format!("window{shape}"));
                }
                gallery.window.destroy();
            }
        }
        let gallery = Gallery::new(app, theme, (860, 720));
        gallery.window.present();
        for (name, dialog) in [
            ("dialog-password", password_dialog(&gallery.window)),
            ("dialog-forget", forget_dialog(&gallery.window)),
        ] {
            dialog.present();
            settle();
            let sheet = dialog.window().child().expect("its sheet");
            lay_out(&sheet);
            draw(&sheet, scheme, folder, name);
            dialog.window().destroy();
        }
        gallery.window.destroy();
        for accent in Accent::ALL {
            theme.set_accent(accent);
            let gallery = Gallery::new(app, theme, (860, 720));
            gallery.sidebar.stack().set_visible_child_name("fields");
            gallery.window.present();
            settle();
            let window = gallery.window.child().expect("the window's content");
            lay_out(&window);
            draw(&window, scheme, folder, &format!("accent-{}", accent.id));
            gallery.window.destroy();
        }
        theme.set_accent(Accent::ALL[0]);
    }
}

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("ai.skyarch.Gallery")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(|app| {
        let theme = Theme::install("");
        set_text_size();
        if let Some(folder) = std::env::var_os("GALLERY_PNG").map(PathBuf::from) {
            draw_all(app, &theme, &folder);
            app.quit();
            return;
        }
        theme.scheme("dark");
        let gallery = Gallery::new(app, &theme, (860, 720));
        gallery.window.present();
        // For as long as the window shows.
        std::mem::forget(gallery);
    });
    app.run()
}
