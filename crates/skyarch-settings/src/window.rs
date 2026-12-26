//! The settings window: its pages down the side, each made when it's first shown.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib};
use skyarch_ui::{self as ui, Sidebar, Toasts};

use crate::about;
use crate::agents::AgentsPage;
use crate::api::ApiPage;
use crate::appearance::AppearancePage;
use crate::bluetooth::BluetoothPage;
use crate::defaults::DefaultsPage;
use crate::display::DisplayPage;
use crate::features::FeaturesPage;
use crate::icons::IconsPage;
use crate::keyboard::KeyboardPage;
use crate::local::LocalPage;
use crate::network::NetworkList;
use crate::pieces::{Following, PERSONS};
use crate::power::PowerPage;
use crate::region::RegionPage;
use crate::shortcuts::ShortcutsPage;
use crate::skills::SkillsPage;
use crate::sound::SoundPage;
use crate::updates::{self, UpdatesPage};
use crate::voice::VoicePage;

/// What a page is made of: what it shows, and what has to be kept while it does.
pub(crate) type Made = (gtk::Widget, Rc<dyn Any>);

/// A page of the window.
#[derive(Debug, Clone, Copy)]
pub struct Page {
    /// What opens it: `skyarch-settings network`.
    pub name: &'static str,
    pub title: &'static str,
    icon: &'static str,
    /// The heading it's under, on the first of each group.
    group: &'static str,
    make: fn(&Toasts) -> Made,
}

/// Every page, in order.
pub const PAGES: &[Page] = &[
    Page {
        name: "network",
        title: "Network",
        icon: "lucide-wifi-symbolic",
        group: "Connections",
        make: |toasts| {
            let networks = NetworkList::new(toasts);
            (networks.root().clone(), networks)
        },
    },
    Page {
        name: "bluetooth",
        title: "Bluetooth",
        icon: "lucide-bluetooth-symbolic",
        group: "",
        make: |toasts| {
            let bluetooth = BluetoothPage::new(toasts);
            (bluetooth.root().clone(), bluetooth)
        },
    },
    Page {
        name: "display",
        title: "Display",
        icon: "lucide-monitor-symbolic",
        group: "Devices",
        make: |toasts| {
            let display = DisplayPage::new(toasts);
            (display.root().clone(), display)
        },
    },
    Page {
        name: "sound",
        title: "Sound",
        icon: "lucide-volume-2-symbolic",
        group: "",
        make: |toasts| {
            let sound = SoundPage::new(toasts);
            (sound.root().clone(), sound)
        },
    },
    Page {
        name: "keyboard",
        title: "Keyboard & pointer",
        icon: "lucide-keyboard-symbolic",
        group: "",
        make: |toasts| {
            let keyboard = KeyboardPage::new(toasts);
            (keyboard.root().clone(), keyboard)
        },
    },
    Page {
        name: "shortcuts",
        title: "Shortcuts",
        icon: "lucide-zap-symbolic",
        group: "",
        make: |toasts| {
            let shortcuts = ShortcutsPage::new(toasts);
            (shortcuts.root().clone(), shortcuts)
        },
    },
    Page {
        name: "power",
        title: "Power",
        icon: "lucide-battery-symbolic",
        group: "",
        make: |toasts| {
            let power = PowerPage::new(toasts);
            (power.root().clone(), power)
        },
    },
    Page {
        name: "appearance",
        title: "Appearance",
        icon: "lucide-palette-symbolic",
        group: "Desktop",
        make: |_| {
            let appearance = AppearancePage::new();
            (appearance.root().clone(), appearance)
        },
    },
    Page {
        name: "icons",
        title: "Icons",
        icon: "lucide-image-symbolic",
        group: "",
        make: |toasts| {
            let icons = IconsPage::new(toasts);
            (icons.root().clone(), icons)
        },
    },
    Page {
        name: "defaults",
        title: "Default apps",
        icon: "lucide-layout-grid-symbolic",
        group: "",
        make: |toasts| {
            let defaults = DefaultsPage::new(toasts);
            (defaults.root().clone().upcast(), defaults)
        },
    },
    Page {
        name: "agents",
        title: "Agents",
        icon: "lucide-bot-symbolic",
        group: "Agent",
        make: |toasts| {
            let agents = AgentsPage::new(toasts);
            (agents.root().clone(), agents)
        },
    },
    Page {
        name: "api",
        title: "API models",
        icon: "lucide-key-round-symbolic",
        group: "",
        make: |toasts| {
            let api = ApiPage::new(toasts);
            (api.root().clone(), api)
        },
    },
    Page {
        name: "local",
        title: "Local model",
        icon: "lucide-hard-drive-symbolic",
        group: "",
        make: |toasts| {
            let local = LocalPage::new(toasts);
            (local.root().clone(), local)
        },
    },
    Page {
        name: "voice",
        title: "Voice",
        icon: "lucide-mic-symbolic",
        group: "",
        make: |toasts| {
            let voice = VoicePage::new(toasts);
            (voice.root().clone(), voice)
        },
    },
    Page {
        name: "skills",
        title: "Skills",
        icon: "lucide-book-open-symbolic",
        group: "",
        make: |toasts| {
            let skills = SkillsPage::new(toasts);
            (skills.root().clone(), skills)
        },
    },
    Page {
        name: "features",
        title: "Custom features",
        icon: "lucide-package-symbolic",
        group: "",
        make: |toasts| {
            let features = FeaturesPage::new(toasts);
            (features.root().clone(), features)
        },
    },
    Page {
        name: "region",
        title: "Date, time & region",
        icon: "lucide-calendar-symbolic",
        group: "System",
        make: |toasts| {
            let region = RegionPage::new(toasts);
            (region.root().clone(), region)
        },
    },
    Page {
        name: updates::NAME,
        title: "Updates",
        icon: updates::ICON,
        group: "",
        make: |toasts| {
            let updates = UpdatesPage::new(toasts);
            (updates.root().clone(), updates)
        },
    },
    Page {
        name: "about",
        title: "About",
        icon: "lucide-info-symbolic",
        group: "",
        make: about::page,
    },
];

/// The window's title while `page` is in front. Those that let an agent spend the person's money or reach a
/// service, or say what it does, are named in it, and so is that of the icons, which are the person's to choose: skyarchd refuses the agent such a window (its `own::is_shells`).
pub fn title(page: &Page) -> String {
    match page.name {
        "agents" | "api" | "local" | "skills" | "features" | "icons" => {
            format!("{PERSONS}{}", page.title)
        }
        _ => "Settings".to_owned(),
    }
}

/// The window. Keep it for as long as it's open.
pub struct Window {
    window: gtk::ApplicationWindow,
    sidebar: Rc<Sidebar>,
    toasts: Toasts,
    /// The place of each page, by its name.
    places: HashMap<&'static str, gtk::Box>,
    made: RefCell<HashMap<&'static str, Rc<dyn Any>>>,
    /// Shows at their entry that updates wait.
    _marks: Following,
}

impl std::fmt::Debug for Window {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Window")
            .field("window", &self.window)
            .finish_non_exhaustive()
    }
}

impl Window {
    pub fn new(app: &gtk::Application) -> Rc<Window> {
        let window = ui::window(app, "Settings", (900, 680));
        let sidebar = Sidebar::new("Settings");
        let toasts = Toasts::new(sidebar.root());
        window.set_child(Some(toasts.root()));
        let mut places = HashMap::new();
        for page in PAGES {
            if !page.group.is_empty() {
                sidebar.group(page.group);
            }
            let place = ui::column();
            place.append(&ui::page_title(page.title));
            let scrolled = ui::scrolled(&place);
            scrolled.set_hscrollbar_policy(gtk::PolicyType::Never);
            sidebar.add(page.name, page.title, page.icon, &scrolled);
            places.insert(page.name, place);
        }
        let this = Rc::new(Window {
            window,
            _marks: updates::mark(&sidebar),
            sidebar,
            toasts,
            places,
            made: RefCell::default(),
        });
        let shown = Rc::downgrade(&this);
        this.sidebar
            .stack()
            .connect_visible_child_name_notify(move |_| {
                if let Some(this) = shown.upgrade() {
                    this.make_front();
                }
            });
        // For a page that leads to another one.
        let page = gio::SimpleAction::new("page", Some(glib::VariantTy::STRING));
        let asked = Rc::downgrade(&this);
        page.connect_activate(move |_, name| {
            if let (Some(this), Some(name)) = (asked.upgrade(), name.and_then(|n| n.str())) {
                this.show(name);
            }
        });
        this.window.add_action(&page);
        this.make_front();
        this
    }

    pub fn window(&self) -> &gtk::ApplicationWindow {
        &self.window
    }

    /// Goes to a page, if there is one of that name.
    pub fn show(&self, name: &str) {
        if self.places.contains_key(name) {
            self.sidebar.stack().set_visible_child_name(name);
        }
    }

    /// Goes to the agents, with the one named `id` unfolded.
    pub fn show_agent(&self, id: &str) {
        self.show("agents");
        let page = self.made.borrow().get("agents").cloned();
        if let Some(agents) = page.and_then(|page| page.downcast::<AgentsPage>().ok()) {
            agents.open(id);
        }
    }

    /// Goes to the icons, with the draft `id` that the agent drew.
    pub fn show_draft(&self, id: &str) {
        self.show("icons");
        let page = self.made.borrow().get("icons").cloned();
        if let Some(icons) = page.and_then(|page| page.downcast::<IconsPage>().ok()) {
            icons.open_draft(id);
        }
    }

    /// Makes the page in front, if it wasn't yet.
    fn make_front(&self) {
        let front = self.sidebar.stack().visible_child_name();
        let Some(page) = PAGES
            .iter()
            .find(|page| front.as_deref() == Some(page.name))
        else {
            return;
        };
        // Before the page can be used.
        self.window.set_title(Some(&title(page)));
        if self.made.borrow().contains_key(page.name) {
            return;
        }
        let (widget, kept) = (page.make)(&self.toasts);
        self.places[page.name].append(&widget);
        self.made.borrow_mut().insert(page.name, kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// skyarchd goes by the title: an agent gets no such window.
    #[test]
    fn what_only_the_person_uses_says_so_in_its_title() {
        let theirs: Vec<&str> = PAGES
            .iter()
            .filter(|page| title(page).starts_with(PERSONS))
            .map(|page| page.name)
            .collect();
        let known = ["icons", "agents", "api", "local", "skills", "features"];
        assert_eq!(theirs, known);
        // skyarchd's `own::PERSONS_PAGES` has the same titles.
        let own = include_str!("../../skyarchd/src/own.rs");
        for page in PAGES.iter().filter(|page| known.contains(&page.name)) {
            assert!(
                own.contains(&format!("\n    {:?},\n", page.title)),
                "{}",
                page.title
            );
        }
    }

    /// Quick search and the agent find a page by its entry.
    #[test]
    fn every_page_has_a_desktop_entry() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/applications");
        let entries: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        for page in PAGES {
            let exec = format!("Exec=skyarch-settings {}", page.name);
            let found = entries
                .iter()
                .any(|entry| entry.lines().any(|line| line == exec));
            assert!(found, "no desktop entry runs {exec:?}");
        }
    }
}
