//! Appearance: dark or light, the accent, the size of text, motion, and what skyarch's shell shows.
//! All of it is in GSettings, where the shell and other apps follow it; so do the controls here.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Align, Orientation, gio, glib};
use skyarch_system::look::{Look, Style};
use skyarch_system::regions;
use skyarch_ui::{self as ui, Accent, RadioCards, Row, Select, Tone};

use crate::pieces::{Following, away, keep};

const INTERFACE: &str = "org.gnome.desktop.interface";
const SHELL: &str = "ai.skyarch.Shell";
/// The wallpaper's sky is the time zone's: the key is empty.
const TIME_ZONE: &str = "zone";

/// The page. Keep it for as long as its [`root`](Self::root) is shown.
#[derive(Debug)]
pub struct AppearancePage {
    root: gtk::Widget,
    /// Their signals are what the controls follow.
    _settings: Vec<gio::Settings>,
    _following: Option<Following>,
}

impl AppearancePage {
    pub fn new() -> Rc<AppearancePage> {
        let page = gtk::Box::new(Orientation::Vertical, 12);
        let mut kept = Vec::new();
        let mut following = None;
        match schema(INTERFACE) {
            Some(interface) => {
                looks(&page, &interface);
                kept.push(interface);
            }
            None => page.append(&ui::notice(
                "The desktop's settings (gsettings-desktop-schemas) aren't installed.",
                Tone::Plain,
            )),
        }
        match schema(SHELL) {
            Some(shell) => {
                if has(&shell, "app-look") {
                    apps(&page, &shell);
                }
                following = desktop(&page, &shell);
                if has(&shell, "hand-everywhere") {
                    hand(&page, &shell);
                }
                if has(&shell, "agent-pointer") {
                    agent(&page, &shell);
                }
                kept.push(shell);
            }
            None => page.append(&ui::notice(
                "The settings of skyarch's bar and wallpaper aren't installed.",
                Tone::Plain,
            )),
        }
        Rc::new(AppearancePage {
            root: page.upcast(),
            _settings: kept,
            _following: following,
        })
    }

    pub fn root(&self) -> &gtk::Widget {
        &self.root
    }
}

/// The settings of a schema, if it's installed: asking for one that isn't ends the program.
fn schema(id: &str) -> Option<gio::Settings> {
    gio::SettingsSchemaSource::default()?.lookup(id, true)?;
    Some(gio::Settings::new(id))
}

/// Whether its schema has `key`: an older one may not.
fn has(settings: &gio::Settings, key: &str) -> bool {
    settings
        .settings_schema()
        .is_some_and(|schema| schema.has_key(key))
}

/// Calls `show` now, and after each change of `key`.
fn follow(settings: &gio::Settings, key: &str, show: impl Fn(&gio::Settings) + 'static) {
    show(settings);
    settings.connect_changed(Some(key), move |settings, _| show(settings));
}

/// A setting that can't be written is one an administrator holds; it's then shown as it is.
fn written(done: Result<(), glib::BoolError>) {
    if let Err(e) = done {
        eprintln!("skyarch-settings: {e}");
    }
}

fn looks(page: &gtk::Box, interface: &gio::Settings) {
    page.append(&ui::heading("Colours"));
    let schemes = RadioCards::new("Dark or light", Orientation::Horizontal);
    schemes.add("prefer-dark", "Dark", "", "lucide-moon-symbolic");
    schemes.add("prefer-light", "Light", "", "lucide-sun-symbolic");
    page.append(schemes.root());
    let shown = schemes.clone();
    follow(interface, "color-scheme", move |interface| {
        let dark = interface.string("color-scheme") == "prefer-dark";
        // No preference is light, as apps have it.
        shown.choose(Some(if dark { "prefer-dark" } else { "prefer-light" }));
    });
    let settings = interface.clone();
    schemes.connect_chosen(move |id| written(settings.set_string("color-scheme", id)));

    let list = ui::list();
    if has(interface, "accent-color") {
        let accents = RadioCards::new("Accent colour", Orientation::Horizontal);
        accents.root().set_spacing(4);
        accents.root().set_halign(Align::Start);
        for accent in Accent::ALL {
            accents.add_accent(accent);
        }
        list.append(
            Row::new(
                "Accent",
                "What is chosen, focused, or the one thing to press",
            )
            .under(accents.root())
            .root(),
        );
        let shown = accents.clone();
        follow(interface, "accent-color", move |interface| {
            shown.choose(Some(&interface.string("accent-color")));
        });
        let settings = interface.clone();
        accents.connect_chosen(move |id| written(settings.set_string("accent-color", id)));
    }
    page.append(&list);

    page.append(&ui::heading("Reading"));
    let list = ui::list();
    let size = Select::new("Text size");
    list.append(
        Row::new("Text size", "Everything else stays as large as it is")
            .with(size.root())
            .root(),
    );
    let shown = size.clone();
    follow(interface, "text-scaling-factor", move |interface| {
        let now = (interface.double("text-scaling-factor") * 100.0).round() as u32;
        let mut sizes = vec![90, 100, 110, 125, 150, 175, 200];
        if !sizes.contains(&now) {
            sizes.push(now);
            sizes.sort_unstable();
        }
        let choices: Vec<_> = sizes
            .iter()
            .map(|size| (size.to_string(), format!("{size} %")))
            .collect();
        shown.set_choices(&choices);
        shown.choose(Some(&now.to_string()));
    });
    let settings = interface.clone();
    size.connect_chosen(move |id| {
        if let Ok(percent) = id.parse::<f64>() {
            written(settings.set_double("text-scaling-factor", percent / 100.0));
        }
    });
    let still = ui::switch();
    interface
        .bind("enable-animations", &still, "active")
        .flags(gio::SettingsBindFlags::DEFAULT | gio::SettingsBindFlags::INVERT_BOOLEAN)
        .build();
    list.append(
        Row::new("Less motion", "Windows' contents change without sliding")
            .with(&still)
            .root(),
    );
    page.append(&list);
}

/// Whether libadwaita's apps look like this window. The shell sees to it.
fn apps(page: &gtk::Box, shell: &gio::Settings) {
    page.append(&ui::heading("Apps"));
    let list = ui::list();
    let look = ui::switch();
    shell.bind("app-look", &look, "active").build();
    list.append(
        Row::new(
            "Apps in skyarch's look",
            "Files and other GNOME apps, from the next time they open",
        )
        .with(&look)
        .root(),
    );
    page.append(&list);
    let here = Look::here();
    let own = |look: &Look| look.style().is_ok_and(|style| style == Style::Own);
    if let Some(sheet) = here.as_ref().filter(|l| own(l)).and_then(Look::sheet) {
        page.append(&ui::notice(
            &format!(
                "You have a style of your own, in ~/.config/gtk-4.0/gtk.css, and it stays as it is. For \
                 both, put this at its top: @import url(\"file://{}\");",
                sheet.display()
            ),
            Tone::Plain,
        ));
    }
}

/// Whether the hand shows over what can be clicked in all windows.
fn hand(page: &gtk::Box, shell: &gio::Settings) {
    page.append(&ui::heading("Pointer"));
    let list = ui::list();
    let everywhere = ui::switch();
    shell.bind("hand-everywhere", &everywhere, "active").build();
    let words = "Also in apps that keep the arrow over their buttons";
    list.append(
        Row::new("Hand over what can be clicked", words)
            .with(&everywhere)
            .root(),
    );
    page.append(&list);
}

/// Whether the agent's own pointer shows where it acts.
fn agent(page: &gtk::Box, shell: &gio::Settings) {
    page.append(&ui::heading("Agent"));
    let list = ui::list();
    let pointer = ui::switch();
    shell.bind("agent-pointer", &pointer, "active").build();
    let words = "A pointer of its own shows where the agent clicks";
    list.append(Row::new("Agent's pointer", words).with(&pointer).root());
    page.append(&list);
}

/// The bar, the dock and the wallpaper. What it returns fills the list of cities.
fn desktop(page: &gtk::Box, shell: &gio::Settings) -> Option<Following> {
    page.append(&ui::heading("Bar and dock"));
    let list = ui::list();
    let position = Select::new("Where the bar is");
    position.set_choices(&[("top", "Top"), ("bottom", "Bottom")]);
    list.append(Row::new("Bar", "").with(position.root()).root());
    let shown = position.clone();
    follow(shell, "bar-position", move |shell| {
        shown.choose(Some(&shell.string("bar-position")));
    });
    let settings = shell.clone();
    position.connect_chosen(move |id| written(settings.set_string("bar-position", id)));
    let dock = ui::switch();
    shell.bind("dock", &dock, "active").build();
    list.append(
        Row::new("Dock", "Pinned apps along the bottom of each display")
            .with(&dock)
            .root(),
    );
    page.append(&list);

    // An older shell.
    if !has(shell, "wallpaper") || !has(shell, "sky-city") {
        return None;
    }
    page.append(&ui::heading("Wallpaper"));
    let list = ui::list();
    let wallpaper = ui::switch();
    shell.bind("wallpaper", &wallpaper, "active").build();
    list.append(
        Row::new(
            "The sky over the sea",
            "The stars and planets that are above you now. Off leaves it to another program.",
        )
        .with_icon("lucide-image-symbolic")
        .with(&wallpaper)
        .root(),
    );
    let city = Select::searchable("City whose sky it is");
    let row = Row::new("Whose sky", "").with(city.root());
    list.append(row.root());
    shell
        .bind("wallpaper", row.root(), "sensitive")
        .flags(gio::SettingsBindFlags::GET)
        .build();
    page.append(&list);
    let settings = shell.clone();
    city.connect_chosen(move |id| {
        let id = if id == TIME_ZONE { "" } else { id };
        written(settings.set_string("sky-city", id));
    });
    let settings = shell.clone();
    Some(keep(async move {
        let zones = away(regions::zones).await.unwrap_or_default();
        let cities: Vec<(String, String)> = zones
            .into_iter()
            .filter(|zone| zone.id != "UTC")
            .map(|zone| (zone.id, zone.name))
            .collect();
        follow(&settings, "sky-city", move |shell| {
            let now = shell.string("sky-city").to_string();
            let mut choices = vec![(TIME_ZONE.to_owned(), "The time zone's city".to_owned())];
            // One set by name, or by coordinates.
            if !now.is_empty() && !cities.iter().any(|(id, _)| *id == now) {
                choices.push((now.clone(), now.clone()));
            }
            choices.extend(cities.iter().cloned());
            city.set_choices(&choices);
            city.choose(Some(if now.is_empty() { TIME_ZONE } else { &now }));
        });
    }))
}
