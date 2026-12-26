//! The icons of apps, as skyarch's own windows show them.
//!
//! GTK follows the desktop's icon theme, which may be made of a set (`skyarch-icons`). Two things are left to do here: an
//! app whose desktop entry names a file has its icon in a set under a name of its own, and an app without one in a theme,
//! which shows a stand-in, may have one in the next.

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::{gdk, glib};
use skyarch_apps::App;
use skyarch_icons::Key;

use crate::logo::in_place_of;

/// For an app that has none.
pub const FALLBACK: &str = "application-x-executable";

/// What an app's icon goes by.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppIcon {
    /// In a set.
    key: Option<String>,
    /// In its desktop entry: a name, or a file.
    icon: Option<String>,
}

impl AppIcon {
    pub fn of(app: &App) -> AppIcon {
        AppIcon {
            key: Key::of(app).map(|key| key.to_string()),
            icon: app.icon.clone(),
        }
    }

    /// One by its name in the theme.
    pub fn named(name: &str) -> AppIcon {
        AppIcon {
            key: None,
            icon: Some(name.to_owned()),
        }
    }

    /// Puts it into `image`, now and whenever the icon theme changes.
    pub fn show(&self, image: &gtk::Image) {
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let theme = gtk::IconTheme::for_display(&display);
        let shown = self.found(&theme);
        shown.put(image);
        remember(&theme, image, self, shown);
    }

    fn found(&self, theme: &gtk::IconTheme) -> Shown {
        let in_theme = |name: &&String| theme.has_icon(name);
        // Of an agent. A set has both of OpenCode's.
        if let Some(name) = self.icon.as_deref().and_then(in_place_of) {
            return Shown::Name(name);
        }
        if let Some(key) = self.key.as_ref().filter(in_theme) {
            return Shown::Name(key.clone());
        }
        match &self.icon {
            Some(path) if path.starts_with('/') => Shown::File(path.clone()),
            Some(name) if in_theme(&name) => Shown::Name(name.clone()),
            _ => Shown::Name(FALLBACK.to_owned()),
        }
    }
}

/// What was put into an image.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shown {
    Name(String),
    File(String),
}

impl Shown {
    fn put(&self, image: &gtk::Image) {
        match self {
            Shown::Name(name) => image.set_icon_name(Some(name)),
            Shown::File(path) => image.set_from_file(Some(path)),
        }
    }
}

struct Kept {
    image: glib::WeakRef<gtk::Image>,
    icon: AppIcon,
    shown: Shown,
    /// What GTK then says it has.
    has: Has,
}

type Has = (Option<glib::GString>, Option<gdk::Paintable>);

fn has(image: &gtk::Image) -> Has {
    (image.icon_name(), image.paintable())
}

thread_local! {
    static KEPT: RefCell<Vec<Kept>> = const { RefCell::new(Vec::new()) };
    /// As many as there may be before those that are gone are looked for.
    static ROOM: Cell<usize> = const { Cell::new(0) };
}

/// Has `image` follow the theme.
fn remember(theme: &gtk::IconTheme, image: &gtk::Image, icon: &AppIcon, shown: Shown) {
    KEPT.with_borrow_mut(|kept| {
        if ROOM.get() == 0 {
            theme.connect_changed(redraw);
        }
        if kept.len() >= ROOM.get() {
            kept.retain(|one| one.image.upgrade().is_some());
            ROOM.set((kept.len() * 2).max(64));
        }
        let icon = icon.clone();
        let of = |one: &&mut Kept| one.image.upgrade().as_ref() == Some(image);
        match kept.iter_mut().find(of) {
            Some(one) => (one.icon, one.shown, one.has) = (icon, shown, has(image)),
            None => kept.push(Kept {
                image: image.downgrade(),
                icon,
                shown,
                has: has(image),
            }),
        }
    });
}

fn redraw(theme: &gtk::IconTheme) {
    KEPT.with_borrow_mut(|kept| {
        kept.retain_mut(|one| {
            let Some(image) = one.image.upgrade() else {
                return false;
            };
            // It was given something else since.
            if one.has != has(&image) {
                return false;
            }
            let shown = one.icon.found(theme);
            // The same name with another picture GTK draws by itself.
            if shown != one.shown {
                shown.put(&image);
                (one.shown, one.has) = (shown, has(&image));
            }
            true
        });
    });
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// Needs a display.
    #[test]
    #[ignore = "needs a display"]
    fn an_app_without_an_icon_gets_that_of_the_next_theme() {
        gtk::init().unwrap();
        let folder = std::env::temp_dir().join(format!("skyarch-app-icon-{}", std::process::id()));
        let apps = folder.join("one/scalable/apps");
        fs::create_dir_all(&apps).unwrap();
        let index = "[Icon Theme]\nName=one\nInherits=hicolor\nDirectories=scalable/apps\n\n\
                     [scalable/apps]\nSize=128\nMinSize=8\nMaxSize=512\nType=Scalable\n";
        fs::write(folder.join("one/index.theme"), index).unwrap();
        let square = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><path d="M0 0h9v9z"/></svg>"#;
        for name in ["nowhere", "skyarch-app-file"] {
            fs::write(apps.join(format!("{name}.svg")), square).unwrap();
        }
        let theme = gtk::IconTheme::for_display(&gdk::Display::default().unwrap());
        theme.add_search_path(&folder);
        let [missing, file, other] = [(); 3].map(|()| gtk::Image::new());
        let by_name = AppIcon {
            key: Some("nowhere".into()),
            icon: Some("nowhere".into()),
        };
        by_name.show(&missing);
        AppIcon {
            key: Some("skyarch-app-file".into()),
            icon: Some(apps.join("nowhere.svg").display().to_string()),
        }
        .show(&file);
        by_name.show(&other);
        assert_eq!(missing.icon_name().as_deref(), Some(FALLBACK));
        assert_eq!(file.icon_name(), None);
        // It has something else by then, which stays.
        other.set_icon_name(Some("lucide-x-symbolic"));
        let settings = gtk::Settings::default().unwrap();
        let before = settings.gtk_icon_theme_name();
        settings.set_gtk_icon_theme_name(Some("one"));
        let wait = || {
            let context = glib::MainContext::default();
            for _ in 0..50 {
                while context.iteration(false) {}
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
        };
        wait();
        assert_eq!(missing.icon_name().as_deref(), Some("nowhere"));
        assert_eq!(file.icon_name().as_deref(), Some("skyarch-app-file"));
        assert_eq!(other.icon_name().as_deref(), Some("lucide-x-symbolic"));
        settings.set_gtk_icon_theme_name(before.as_deref());
        wait();
        assert_eq!(missing.icon_name().as_deref(), Some(FALLBACK));
        assert_eq!(file.icon_name(), None);
        fs::remove_dir_all(&folder).unwrap();
    }
}
